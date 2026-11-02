use super::{
    Actor, AggregateId, ArtifactRef, CommandId, CommitReceipt, CreateMissionInput,
    CreateSliceInput, CreateWorkInput, DomainEvent, OwnerFence, ProjectId, QueueItemId, RunId,
    Scope, SeatId, Store, StoreError, TaskId, append_event, parse_id, payload_hash, replay_receipt,
    save_receipt, validate_project_exists, validate_scope_parents, validate_seat_membership,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

/// Input for atomically creating a task, its first obligation, and its pinned user message.
pub struct CreateTaskWithInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub task: TaskId,
    pub title: String,
    pub queue_item: QueueItemId,
    pub owner: SeatId,
    pub input: ArtifactRef,
}

fn persist_create_work(
    transaction: &rusqlite::Transaction<'_>,
    input: &CreateWorkInput,
    payload_hash: &hull_core::ContentHash,
    routine_operation: Option<CommandId>,
) -> Result<CommitReceipt, StoreError> {
    validate_scope_parents(transaction, &input.scope)?;
    validate_seat_membership(transaction, input.scope.project(), input.owner)?;
    transaction.execute(
        "INSERT INTO tasks(id,project_id,title) VALUES(?1,?2,?3)",
        params![
            input.task.to_string(),
            input.scope.project().to_string(),
            input.title
        ],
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
        transaction,
        &input.scope,
        AggregateId::Task(input.task),
        1,
        input.command_id,
        Actor::User,
        DomainEvent::TaskCreated {
            task: input.task,
            title: input.title.clone(),
        },
    )?;
    append_event(
        transaction,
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
        transaction,
        &input.scope,
        AggregateId::Task(input.task),
        2,
        input.command_id,
        Actor::User,
        DomainEvent::WorkIntentRecorded {
            task: input.task,
            outcome: input.outcome.clone(),
            done_condition: input.done_condition.clone(),
            source_revision: input.source_revision.clone(),
        },
    )?;
    let receipt = CommitReceipt {
        command_id: input.command_id,
        first_cursor: Some(first),
        last_cursor: Some(last),
        task: Some(input.task),
        queue_item: Some(input.first_obligation),
    };
    if let Some(operation_id) = routine_operation {
        super::save_routine_receipt(transaction, payload_hash, &receipt, operation_id)?;
    } else {
        save_receipt(transaction, payload_hash, &receipt)?;
    }
    Ok(receipt)
}

impl Store {
    /// Computes the canonical `CreateWork` commitment Runtime must freeze before creation.
    ///
    /// # Errors
    /// Returns an error if the input cannot be serialized into its canonical commitment.
    pub fn routine_create_work_stage_binding(
        input: &CreateWorkInput,
    ) -> Result<super::RoutineSendStageBinding, StoreError> {
        let hash = payload_hash(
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
        Ok(super::RoutineSendStageBinding {
            command_id: input.command_id,
            input_hash: hash.as_str().to_owned(),
            held_message: None,
            held_seat: None,
        })
    }

    /// Creates a mission in a project and records its event and receipt atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the replay payload conflicts, the project is missing, or persistence
    /// fails.
    pub fn create_mission(&self, input: CreateMissionInput) -> Result<CommitReceipt, StoreError> {
        self.create_mission_inner(input, None)
    }

    /// Creates a mission only if the verified run owner is still the active project lead.
    ///
    /// # Errors
    /// Returns an error if the run fence is stale, the project lead changed, or the command fails.
    pub fn create_mission_for_lead(
        &self,
        input: CreateMissionInput,
        run: RunId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.create_mission_inner(input, Some((run, fence)))
    }

    fn create_mission_inner(
        &self,
        input: CreateMissionInput,
        lead_run: Option<(RunId, OwnerFence)>,
    ) -> Result<CommitReceipt, StoreError> {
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
            let actor = match lead_run {
                Some((run, fence)) => {
                    super::team_composition::validate_lead_mutation(
                        &transaction,
                        input.project,
                        Actor::Seat(fence.seat),
                        Some((run, fence)),
                    )?;
                    Actor::Seat(fence.seat)
                }
                None => Actor::User,
            };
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
                actor,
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
        self.create_slice_inner(input, None)
    }

    /// Creates a slice for the active project lead under an existing mission.
    ///
    /// The lead and run fence are checked in the same transaction as the slice write.
    ///
    /// # Errors
    ///
    /// Returns an error if the replay payload conflicts, the lead/run fence is stale, the parent
    /// mission is invalid, or persistence fails.
    pub fn create_slice_for_lead(
        &self,
        input: CreateSliceInput,
        run: RunId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.create_slice_inner(input, Some((run, fence)))
    }

    fn create_slice_inner(
        &self,
        input: CreateSliceInput,
        lead_run: Option<(RunId, OwnerFence)>,
    ) -> Result<CommitReceipt, StoreError> {
        let actor = lead_run
            .as_ref()
            .map_or(Actor::User, |(_, fence)| Actor::Seat(fence.seat));
        let payload_hash =
            payload_hash("create_slice", &(&input.parent, input.slice, &input.name))?;
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if input.parent.mission().is_none() || input.parent.slice().is_some() {
                return Err(StoreError::MissionNotFound);
            }
            if let Some((run, fence)) = lead_run {
                super::team_composition::validate_lead_mutation(
                    &transaction,
                    input.parent.project(),
                    Actor::Seat(fence.seat),
                    Some((run, fence)),
                )?;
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
                actor,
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
        self.create_work_inner(input, None)
    }

    /// Creates routine work and advances its durable operation stage in the same transaction.
    ///
    /// # Errors
    /// Returns an error if the intent binding conflicts, the operation is unauthorized, or the
    /// work creation transaction fails.
    pub fn create_work_for_routine(
        &self,
        operation_id: CommandId,
        expected_payload_hash: &str,
        input: CreateWorkInput,
        operation: &super::ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        if input.scope.project() != operation.project() {
            return Err(StoreError::InvalidOperationPermit);
        }
        let _operation_use = operation.enter(self, input.scope.project())?;
        let binding = Self::routine_create_work_stage_binding(&input)?;
        self.create_work_inner(
            input,
            Some(super::routine_send::RoutineSendStageGuard {
                operation_id,
                payload_hash: expected_payload_hash,
                command_id: binding.command_id,
                input_hash: &binding.input_hash,
                stage: super::RoutineSendStage::WorkCreated,
                held_delivery: None,
            }),
        )
    }

    fn create_work_inner(
        &self,
        input: CreateWorkInput,
        routine: Option<super::routine_send::RoutineSendStageGuard<'_>>,
    ) -> Result<CommitReceipt, StoreError> {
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
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(guard) = routine {
                let current = super::routine_send::validate_routine_send_stage(
                    &transaction,
                    input.scope.project(),
                    guard,
                    &[
                        super::RoutineSendStage::IntentRecorded,
                        super::RoutineSendStage::WorkCreated,
                        super::RoutineSendStage::Held,
                        super::RoutineSendStage::GenerateAdmitted,
                    ],
                )?;
                if current != super::RoutineSendStage::IntentRecorded {
                    if let Some(receipt) =
                        replay_receipt(&transaction, input.command_id, &payload_hash)?
                    {
                        transaction.commit()?;
                        return Ok(receipt);
                    }
                    return Err(StoreError::InvalidRoutineSendIntent);
                }
            }
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &payload_hash)? {
                if let Some(guard) = routine {
                    super::routine_send::advance_routine_send(
                        &transaction,
                        input.scope.project(),
                        guard,
                        super::RoutineSendStage::WorkCreated,
                        &receipt,
                    )?;
                    transaction.commit()?;
                }
                return Ok(receipt);
            }
            let receipt = persist_create_work(
                &transaction,
                &input,
                &payload_hash,
                routine.map(|guard| guard.operation_id),
            )?;
            if let Some(guard) = routine {
                super::routine_send::advance_routine_send(
                    &transaction,
                    input.scope.project(),
                    guard,
                    super::RoutineSendStage::WorkCreated,
                    &receipt,
                )?;
            }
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

    /// Creates a project-scoped task, its first queue obligation, and its exact input pin in one
    /// transaction. The artifact itself must already be durable and is verified by Runtime before
    /// this method is called.
    ///
    /// # Errors
    ///
    /// Returns an error if the replay payload conflicts, the project or artifact scope is
    /// invalid, or any database or serialization operation fails.
    pub fn create_task_with_input(
        &self,
        input: CreateTaskWithInput,
    ) -> Result<CommitReceipt, StoreError> {
        let CreateTaskWithInput {
            command_id,
            project,
            task,
            title,
            queue_item,
            owner,
            input,
        } = input;
        let payload_hash = payload_hash(
            "create_task_with_input_v1",
            &(project, task, &title, queue_item, owner, &input),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_task_input_artifact(project, &input)?;
            validate_project_exists(&transaction, project)?;
            let scope = Scope::new(project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            validate_scope_parents(&transaction, &scope)?;
            validate_seat_membership(&transaction, project, owner)?;
            transaction.execute(
                "INSERT INTO tasks(id, project_id, title) VALUES (?1, ?2, ?3)",
                params![task.to_string(), project.to_string(), title],
            )?;
            transaction.execute(
                "INSERT INTO queue_items(id, task_id, owner, state) VALUES (?1, ?2, ?3, 'pending')",
                params![queue_item.to_string(), task.to_string(), owner.to_string()],
            )?;
            transaction.execute(
                "INSERT INTO work_execution_inputs(task_id,project_id,revision,artifact_json)
                 VALUES(?1,?2,1,?3)",
                params![
                    task.to_string(),
                    project.to_string(),
                    serde_json::to_string(&input)?
                ],
            )?;
            let created = append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                1,
                command_id,
                Actor::User,
                DomainEvent::TaskCreated {
                    task,
                    title: title.clone(),
                },
            )?;
            append_event(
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
            let pinned = append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                2,
                command_id,
                Actor::User,
                DomainEvent::WorkExecutionInputPinned {
                    task,
                    revision: 1,
                    artifact: input,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(created),
                last_cursor: Some(pinned),
                task: Some(task),
                queue_item: Some(queue_item),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Returns the durable input artifact pinned to a task in the requested project.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::TaskNotFound`] or [`StoreError::ProjectNotFound`] when the task is
    /// absent or belongs to another project, and a database or decoding error on corrupt state.
    pub fn task_execution_input(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Option<ArtifactRef>, StoreError> {
        self.with_connection(|connection| {
            let task_project: Option<String> = connection
                .query_row(
                    "SELECT project_id FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let task_project = task_project.ok_or(StoreError::TaskNotFound)?;
            if parse_id::<ProjectId>(&task_project)? != project {
                return Err(StoreError::ProjectNotFound);
            }
            let artifact: Option<String> = connection
                .query_row(
                    "SELECT artifact_json FROM work_execution_inputs WHERE task_id=?1 AND project_id=?2",
                    params![task.to_string(), project.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            artifact
                .map(|artifact| serde_json::from_str(&artifact).map_err(StoreError::from))
                .transpose()
        })
    }

    /// Returns a pinned input only while its task has one unblocked pending obligation owned by
    /// `owner` and no admitted run. This permits retry after a pre-admission failure without
    /// replaying work that may already have reached a provider.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::TaskNotFound`] or [`StoreError::ProjectNotFound`] for an absent or
    /// mis-scoped task, [`StoreError::TaskInputNotRetryable`] when the task is not safely retryable,
    /// or a database/decoding error for corrupt state.
    pub fn task_execution_input_for_retry(
        &self,
        project: ProjectId,
        task: TaskId,
        owner: SeatId,
    ) -> Result<ArtifactRef, StoreError> {
        self.with_connection(|connection| {
            let eligibility: Option<(String, i64, i64, bool)> = connection
                .query_row(
                    "SELECT t.project_id,
                            (SELECT COUNT(*) FROM queue_items q WHERE q.task_id=t.id AND q.state='pending'),
                            (SELECT COUNT(*) FROM queue_items q WHERE q.task_id=t.id AND q.state='pending' AND q.owner=?2 AND q.blocked_reason IS NULL),
                            EXISTS(SELECT 1 FROM runs r WHERE r.task_id=t.id)
                       FROM tasks t WHERE t.id=?1",
                    params![task.to_string(), owner.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((task_project, pending_count, owned_pending_count, has_run)) = eligibility
            else {
                return Err(StoreError::TaskNotFound);
            };
            if parse_id::<ProjectId>(&task_project)? != project {
                return Err(StoreError::ProjectNotFound);
            }
            if pending_count != 1 || owned_pending_count != 1 || has_run {
                return Err(StoreError::TaskInputNotRetryable);
            }
            let artifact: Option<String> = connection
                .query_row(
                    "SELECT artifact_json FROM work_execution_inputs WHERE task_id=?1 AND project_id=?2",
                    params![task.to_string(), project.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            artifact
                .map(|artifact| serde_json::from_str(&artifact).map_err(StoreError::from))
                .transpose()?
                .ok_or(StoreError::WorkExecutionInputNotFound)
        })
    }
}

fn validate_task_input_artifact(project: ProjectId, input: &ArtifactRef) -> Result<(), StoreError> {
    let artifact_path = input.path.as_str();
    let project_namespace = project.to_string();
    if artifact_path
        .split_once('/')
        .is_none_or(|(namespace, relative)| namespace != project_namespace || relative.is_empty())
        || input
            .media_type
            .as_deref()
            .is_some_and(|media_type| media_type != "application/json")
    {
        return Err(StoreError::InvalidWorkExecutionInput);
    }
    Ok(())
}
