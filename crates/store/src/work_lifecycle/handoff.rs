use rusqlite::OptionalExtension;

use super::{
    Actor, AggregateId, CommandId, CommitReceipt, DomainEvent, HandoffQueueRow, OwnerFence,
    ProjectId, QueueItemCloseReason, QueueItemId, SeatId, Store, StoreError, TaskId, Transaction,
    TransactionBehavior, WakeId, append_event, next_aggregate_version, params, parse_id,
    payload_hash, replay_receipt, save_receipt, task_event_scope, validate_fence,
    validate_handoff_target_membership,
};

fn validate_handoff_evidence(
    transaction: &Transaction<'_>,
    task: TaskId,
    source: QueueItemId,
    context: &hull_core::WorkHandoffContext,
) -> Result<(), StoreError> {
    for reference in &context.evidence {
        let encoded = serde_json::to_string(reference)?;
        let attached: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_evidence WHERE task_id=?1 AND item_id=?2 AND json(artifact_json)=json(?3))",
            params![task.to_string(), source.to_string(), encoded],
            |row| row.get(0),
        )?;
        if !attached {
            return Err(StoreError::InvalidHandoffEvidence);
        }
    }
    Ok(())
}

impl Store {
    /// Closes a pending queue item, creates its successor, emits ordered events and records a wake.
    ///
    /// # Errors
    ///
    /// Returns an error if the command conflicts with an earlier receipt, the fence or owner is
    /// invalid, the source is not active, recovery has closed admission, or persistence fails.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn handoff(
        &self,
        command_id: CommandId,
        task: TaskId,
        source: QueueItemId,
        successor: QueueItemId,
        from_owner: SeatId,
        to_owner: SeatId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        if source == successor {
            return Err(StoreError::SelfHandoff);
        }
        if from_owner == to_owner {
            return Err(StoreError::SameOwnerHandoff);
        }
        if fence.seat != from_owner {
            return Err(StoreError::WrongOwner);
        }
        let payload_hash = payload_hash(
            "handoff",
            &(task, source, successor, from_owner, to_owner, fence),
        )?;
        let (_, replay) = self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let scope_row: Option<(String, String)> = transaction
                .query_row(
                    "SELECT t.project_id, q.task_id FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE q.id=?1",
                    [source.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((project_text, task_text)) = scope_row else {
                return Err(StoreError::QueueItemNotFound);
            };
            let project = parse_id::<ProjectId>(&project_text)?;
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::TaskNotFound);
            }
            let replay = replay_receipt(&transaction, command_id, &payload_hash)?;
            transaction.commit()?;
            Ok((project, replay))
        })?;
        if let Some(receipt) = replay {
            return Ok(receipt);
        }
        self.handoff_inner(
            command_id, task, source, successor, from_owner, to_owner, fence, None,
        )
    }

    /// Performs a contextual handoff while acquiring the Store's normal project-operation permit.
    ///
    /// Runtime code that already holds a project operation should use
    /// [`Store::handoff_with_context_and_permit`] instead.
    ///
    /// # Errors
    ///
    /// Returns an error if context or selected evidence is invalid, the source is not active, the
    /// owner fence is invalid, or persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn handoff_with_context(
        &self,
        command_id: CommandId,
        task: TaskId,
        source: QueueItemId,
        successor: QueueItemId,
        from_owner: SeatId,
        to_owner: SeatId,
        fence: OwnerFence,
        context: &hull_core::WorkHandoffContext,
    ) -> Result<CommitReceipt, StoreError> {
        context
            .validate()
            .map_err(|_| StoreError::InvalidHandoffContext)?;
        let payload_hash = payload_hash(
            "handoff",
            &(
                task,
                source,
                successor,
                from_owner,
                to_owner,
                fence,
                Some(context),
            ),
        )?;
        let (_, replay) = self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let row: Option<(String, String)> = transaction
                .query_row(
                    "SELECT t.project_id,q.task_id FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE q.id=?1",
                    [source.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((project_text, task_text)) = row else {
                return Err(StoreError::QueueItemNotFound);
            };
            let project = parse_id::<ProjectId>(&project_text)?;
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::TaskNotFound);
            }
            let replay = replay_receipt(&transaction, command_id, &payload_hash)?;
            transaction.commit()?;
            Ok((project, replay))
        })?;
        if let Some(receipt) = replay {
            return Ok(receipt);
        }
        self.handoff_inner(
            command_id,
            task,
            source,
            successor,
            from_owner,
            to_owner,
            fence,
            Some(context),
        )
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn handoff_inner(
        &self,
        command_id: CommandId,
        task: TaskId,
        source: QueueItemId,
        successor: QueueItemId,
        from_owner: SeatId,
        to_owner: SeatId,
        fence: OwnerFence,
        context: Option<&hull_core::WorkHandoffContext>,
    ) -> Result<CommitReceipt, StoreError> {
        if source == successor {
            return Err(StoreError::SelfHandoff);
        }
        if from_owner == to_owner {
            return Err(StoreError::SameOwnerHandoff);
        }
        if fence.seat != from_owner {
            return Err(StoreError::WrongOwner);
        }
        let wake = WakeId::new();
        let payload_hash = match context {
            Some(context) => payload_hash(
                "handoff",
                &(
                    task,
                    source,
                    successor,
                    from_owner,
                    to_owner,
                    fence,
                    Some(context),
                ),
            )?,
            None => payload_hash(
                "handoff",
                &(task, source, successor, from_owner, to_owner, fence),
            )?,
        };
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let scope_row: Option<(String, String)> = transaction
                .query_row(
                    "SELECT t.project_id, q.task_id FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE q.id=?1",
                    [source.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((project_text, task_text)) = scope_row else {
                return Err(StoreError::QueueItemNotFound);
            };
            let _project = parse_id::<ProjectId>(&project_text)?;
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::TaskNotFound);
            }
            // Receipt identity is checked before source state so retries remain valid after commit.
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            let row: Option<HandoffQueueRow> = transaction
                .query_row(
                    "SELECT t.project_id, q.task_id, q.owner, q.successor, q.blocked_reason FROM queue_items q JOIN tasks t ON t.id = q.task_id WHERE q.id = ?1 AND q.state = 'pending'",
                    [source.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )
                .optional()?;
            let Some((project_text, task_text, owner_text, old_successor, blocked_reason)) = row else {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM queue_items WHERE id = ?1)",
                    [source.to_string()],
                    |row| row.get(0),
                )?;
                return Err(if exists {
                    StoreError::QueueItemNotActive
                } else {
                    StoreError::QueueItemNotFound
                });
            };
            let project = parse_id::<ProjectId>(&project_text)?;
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::TaskNotFound);
            }
            if parse_id::<SeatId>(&owner_text)? != from_owner {
                return Err(StoreError::WrongOwner);
            }
            if old_successor.is_some() {
                return Err(StoreError::QueueItemNotActive);
            }
            if blocked_reason.is_some() {
                return Err(StoreError::WorkBlocked);
            }
            if let Some(context) = context {
                validate_handoff_evidence(&transaction, task, source, context)?;
            }
            validate_handoff_target_membership(&transaction, project, task, to_owner)?;
            let target_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects p JOIN tasks t ON t.project_id=p.id WHERE p.id=?1 AND t.id=?2)",
                params![project.to_string(), task.to_string()],
                |row| row.get(0),
            )?;
            if !target_exists {
                return Err(StoreError::TaskNotFound);
            }
            transaction.execute(
                "UPDATE queue_items SET state='handed_off', successor=?2, version=version+1 WHERE id=?1 AND state='pending'",
                params![source.to_string(), successor.to_string()],
            )?;
            let context_json = context.as_ref().map(serde_json::to_string).transpose()?;
            transaction.execute(
                "INSERT INTO queue_items(id, task_id, owner, state, predecessor, handoff_context_json) VALUES (?1, ?2, ?3, 'pending', ?4, ?5)",
                params![successor.to_string(), task.to_string(), to_owner.to_string(), source.to_string(), context_json],
            )?;
            let scope = task_event_scope(&transaction, task, project)?;
            let first_version = next_aggregate_version(
                &transaction,
                "queue_item",
                &source.to_string(),
            )?;
            let first = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(source),
                first_version,
                command_id,
                Actor::Seat(from_owner),
                DomainEvent::QueueItemClosed { task, item: source, reason: QueueItemCloseReason::HandedOff, successor: Some(successor) },
            )?;
            let second_version = next_aggregate_version(
                &transaction,
                "queue_item",
                &source.to_string(),
            )?;
            append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(source),
                second_version,
                command_id,
                Actor::Seat(from_owner),
                DomainEvent::QueueItemHandedOff {
                    task,
                    source,
                    successor,
                    from_owner,
                    to_owner,
                    context: context.cloned(),
                },
            )?;
            let last = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(successor),
                1,
                command_id,
                Actor::Seat(from_owner),
                DomainEvent::QueueItemCreated { task, item: successor, owner: to_owner, predecessor: Some(source) },
            )?;
            transaction.execute(
                "INSERT INTO wake_intents(id, project_id, task_id, target_seat, state) VALUES (?1, ?2, ?3, ?4, 'pending')",
                params![wake.to_string(), project.to_string(), task.to_string(), to_owner.to_string()],
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(first),
                last_cursor: Some(last),
                task: Some(task),
                queue_item: Some(successor),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}
