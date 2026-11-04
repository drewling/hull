use super::{
    CreateDecisionForRunInput, CreateDecisionInput, load_blocker_pin, save_snapshot,
    validate_linked_work,
};
use crate::{CommitReceipt, Store, StoreError};
use hull_core::{
    Actor, AggregateId, AttemptId, CommandId, ContentHash, DecisionBlockerPin, DecisionHopState,
    DecisionQuestionKind, DecisionRevision, DecisionSnapshot, DecisionState, DomainEvent,
    ProjectId, QueueItemId, RunId, TaskId,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior};

pub(super) fn create_decision(
    store: &Store,
    input: &CreateDecisionInput,
) -> Result<CommitReceipt, StoreError> {
    create_decision_inner(store, input, None)
}

pub(super) fn create_decision_for_run(
    store: &Store,
    input: CreateDecisionForRunInput,
) -> Result<CommitReceipt, StoreError> {
    let project = store.with_connection(|connection| {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let project =
            crate::validate_run_attempt_fence(&transaction, input.run, input.attempt, input.fence)
                .map(|(project, _)| project)?;
        transaction.commit()?;
        Ok(project)
    })?;
    let ordinary = CreateDecisionInput {
        command_id: input.command_id,
        actor: input.actor,
        fence: input.fence,
        request: input.request,
    };
    create_decision_inner(store, &ordinary, Some((input.run, input.attempt, project)))
}

fn create_decision_inner(
    store: &Store,
    input: &CreateDecisionInput,
    run_binding: Option<(RunId, AttemptId, ProjectId)>,
) -> Result<CommitReceipt, StoreError> {
    let hash = match run_binding {
        Some((run, attempt, _)) => crate::payload_hash(
            "create_decision_for_run",
            &(run, attempt, input.actor, input.fence, &input.request),
        )?,
        None => crate::payload_hash(
            "create_decision",
            &(input.actor, input.fence, &input.request),
        )?,
    };
    store.with_connection(|connection| {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(binding) = run_binding {
            validate_run_decision_authority(&transaction, binding, input)?;
        }
        if let Some(receipt) = crate::replay_receipt(&transaction, input.command_id, &hash)? {
            return Ok(receipt);
        }
        persist_decision_create(
            transaction,
            input,
            &hash,
            run_binding.map(|(run, _, _)| run),
        )
    })
}

fn validate_run_decision_authority(
    transaction: &Transaction<'_>,
    (run, attempt, project): (RunId, AttemptId, ProjectId),
    input: &CreateDecisionInput,
) -> Result<(), StoreError> {
    crate::execution::validate_run_project(transaction, run, project)?;
    let run_project = crate::validate_run_attempt_fence(transaction, run, attempt, input.fence)?.0;
    let context = crate::load_run_context(transaction, run)?;
    let (run_task_text, source_item_text, run_control_revision): (String, Option<String>, i64) =
        transaction.query_row(
            "SELECT task_id,source_queue_item_id,human_control_revision FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
    let run_task: TaskId = crate::parse_id(&run_task_text)?;
    let source_item: Option<QueueItemId> = source_item_text
        .as_deref()
        .map(crate::parse_id)
        .transpose()?;
    let queue_less_task = crate::run_state::is_queue_less_execution_task(transaction, run_task)?;
    let run_control_revision = u64::try_from(run_control_revision)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if run_control_revision
        != crate::current_human_control_revision(transaction, project, input.fence.seat)?
    {
        return Err(StoreError::RevisionConflict);
    }
    if run_project != project
        || context.task != run_task
        || input.actor != Actor::Seat(input.fence.seat)
        || input.request.origin.requester != input.fence.seat
        || input.request.origin.requester_generation != input.fence.generation
        || input.request.origin.task != Some(run_task)
        || (source_item.is_none() && !queue_less_task)
        || input.request.origin.obligation != source_item
        || input.request.scope != context.scope
    {
        return Err(StoreError::InvalidDecisionState);
    }
    crate::validate_scope_parents(transaction, &input.request.scope)?;
    crate::validate_seat_membership(transaction, project, input.fence.seat)?;
    for hop in &input.request.route {
        if let Actor::Seat(seat) = hop.holder {
            crate::validate_seat_membership(transaction, project, seat)?;
        }
    }
    Ok(())
}

fn persist_decision_create(
    transaction: Transaction<'_>,
    input: &CreateDecisionInput,
    hash: &ContentHash,
    source_run: Option<RunId>,
) -> Result<CommitReceipt, StoreError> {
    let request = &input.request;
    let decision_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM decision_snapshots WHERE decision_id=?1)",
        [request.id.to_string()],
        |row| row.get(0),
    )?;
    if decision_exists {
        return Err(StoreError::DecisionAlreadyExists);
    }
    if request.validate().is_err()
        || request.state != DecisionState::Open
        || request.revision != DecisionRevision::FIRST
        || request.current_hop != Some(0)
        || request.route[0].state != DecisionHopState::Current
        || request
            .route
            .iter()
            .skip(1)
            .any(|hop| hop.state != DecisionHopState::Waiting)
        || input.actor != Actor::Seat(request.origin.requester)
        || input.fence.seat != request.origin.requester
        || input.fence.generation != request.origin.requester_generation
    {
        return Err(StoreError::InvalidDecisionState);
    }
    crate::validate_scope_parents(&transaction, &request.scope)?;
    crate::validate_seat_membership(
        &transaction,
        request.scope.project(),
        request.origin.requester,
    )?;
    for hop in &request.route {
        if let Actor::Seat(seat) = hop.holder {
            crate::validate_seat_membership(&transaction, request.scope.project(), seat)?;
        }
    }
    crate::validate_fence(&transaction, input.fence)?;
    let pin = match (source_run, request.origin.task, request.origin.obligation) {
        (Some(_), Some(task), Some(item)) => Some(block_source_obligation(
            &transaction,
            request,
            task,
            item,
            input.command_id,
        )?),
        // Plain seat sends have a durable task and execution-input pin but intentionally no
        // queue obligation. Their Inbox question must not manufacture or block queued work.
        (Some(_), Some(_), None) => None,
        (Some(_), None, _) => return Err(StoreError::InvalidDecision),
        (_, _, _) => match (
            request.question_kind,
            request.origin.task,
            request.origin.obligation,
        ) {
            (DecisionQuestionKind::ResolveBlock, Some(task), Some(item)) => {
                Some(load_blocker_pin(&transaction, request, task, item)?)
            }
            (DecisionQuestionKind::ResolveBlock, _, _) => {
                return Err(StoreError::InvalidDecision);
            }
            (_, Some(task), Some(item)) => {
                validate_linked_work(&transaction, request, task, item)?;
                None
            }
            (_, None, None) => None,
            _ => return Err(StoreError::InvalidDecision),
        },
    };
    let snapshot = DecisionSnapshot {
        request: request.clone(),
        blocker_pin: pin,
        source_run,
        model_proposal: None,
    };
    let cursor = crate::append_event(
        &transaction,
        &request.scope,
        AggregateId::Decision(request.id),
        request.revision.get(),
        input.command_id,
        input.actor,
        DomainEvent::DecisionCreated {
            snapshot: snapshot.clone(),
        },
    )?;
    save_snapshot(&transaction, &snapshot, cursor)?;
    let receipt = CommitReceipt {
        command_id: input.command_id,
        first_cursor: Some(cursor),
        last_cursor: Some(cursor),
        task: request.origin.task,
        queue_item: request.origin.obligation,
    };
    crate::save_receipt(&transaction, hash, &receipt)?;
    transaction.commit()?;
    Ok(receipt)
}

fn block_source_obligation(
    transaction: &Transaction<'_>,
    request: &hull_core::DecisionRequest,
    task: TaskId,
    item: QueueItemId,
    command_id: CommandId,
) -> Result<DecisionBlockerPin, StoreError> {
    validate_linked_work(transaction, request, task, item)?;
    let row: Option<(String, String, i64, Option<String>)> = transaction
        .query_row(
            "SELECT owner,state,version,blocked_reason FROM queue_items WHERE id=?1 AND task_id=?2",
            rusqlite::params![item.to_string(), task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((owner, state, version, existing_reason)) = row else {
        return Err(StoreError::WorkObligationNotFound);
    };
    if crate::parse_id::<hull_core::SeatId>(&owner)? != request.origin.requester {
        return Err(StoreError::WrongOwner);
    }
    if state != "pending" || existing_reason.is_some() {
        return Err(StoreError::WorkBlocked);
    }
    let reason = format!("Waiting for an answer to decision {}", request.id);
    let changed = transaction.execute(
        "UPDATE queue_items SET blocked_reason=?2,version=version+1 WHERE id=?1 AND task_id=?3 AND state='pending' AND blocked_reason IS NULL AND version=?4",
        rusqlite::params![item.to_string(), reason, task.to_string(), version],
    )?;
    if changed != 1 {
        return Err(StoreError::RevisionConflict);
    }
    let aggregate_version =
        crate::next_aggregate_version(transaction, "queue_item", &item.to_string())?;
    crate::append_event(
        transaction,
        &request.scope,
        AggregateId::QueueItem(item),
        aggregate_version,
        command_id,
        Actor::Seat(request.origin.requester),
        DomainEvent::ObligationBlocked { task, item, reason },
    )?;
    load_blocker_pin(transaction, request, task, item)
}
