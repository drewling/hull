use super::{
    CreateDecisionForRunInput, CreateDecisionInput, load_blocker_pin, save_snapshot,
    validate_linked_work,
};
use crate::{Store, StoreError};
use hull_core::{
    Actor, CommandId, ContentBlock, DecisionBlockerPin, DecisionHopState, DecisionQuestionKind,
    DecisionRevision, DecisionScope, DecisionSnapshot, DecisionSource, DecisionState, Role, RunId,
    RunTarget, TaskId,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior};

pub(super) fn create_decision(
    store: &Store,
    input: &CreateDecisionInput,
) -> Result<(), StoreError> {
    create_decision_inner(store, input, None)
}

pub(super) fn create_decision_for_run(
    store: &Store,
    input: CreateDecisionForRunInput,
) -> Result<(), StoreError> {
    let source = input.source;
    let ordinary = CreateDecisionInput {
        command_id: input.command_id,
        actor: input.actor,
        owner: input.owner,
        request: input.request,
    };
    create_decision_inner(store, &ordinary, Some(source))
}

fn create_decision_inner(
    store: &Store,
    input: &CreateDecisionInput,
    run_binding: Option<DecisionSource>,
) -> Result<(), StoreError> {
    store.with_connection(|connection| {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(binding) = run_binding {
            validate_run_decision_authority(&transaction, binding, input)?;
        }
        persist_decision_create(transaction, input, run_binding)
    })
}

fn validate_run_decision_authority(
    transaction: &Transaction<'_>,
    source: DecisionSource,
    input: &CreateDecisionInput,
) -> Result<(), StoreError> {
    let DecisionSource::ToolCall {
        run,
        attempt,
        assistant_message,
        call,
    } = source
    else {
        return Err(StoreError::InvalidDecisionState);
    };
    let record = crate::load_run(transaction, run)?;
    crate::runs::validate_live_run(transaction, &record, input.owner)?;
    if record.attempt != attempt
        || input.actor != Actor::Seat(input.owner)
        || input.request.origin.requester != input.owner
        || input.request.id.as_uuid() != call.as_uuid()
    {
        return Err(StoreError::InvalidDecisionState);
    }
    match (
        record.context.target,
        input.request.scope,
        input.request.origin.task,
    ) {
        (RunTarget::Host, DecisionScope::Host, None) => {
            crate::seat_view::validate_seat_scope(transaction, None, input.owner)?;
        }
        (
            RunTarget::Project { project, task },
            DecisionScope::Project(scope),
            Some(origin_task),
        ) if task == origin_task && scope == hull_core::Scope::of_project(project) => {
            crate::validate_scope_parents(transaction, &scope)?;
            crate::validate_seat_membership(transaction, project, input.owner)?;
        }
        _ => return Err(StoreError::InvalidDecisionState),
    }
    let message_json: Option<String> = transaction
        .query_row(
            "SELECT message_json FROM transcripts WHERE run_id=?1 AND attempt=?2 AND message_id=?3",
            rusqlite::params![
                run.to_string(),
                attempt.get(),
                assistant_message.to_string()
            ],
            |row| row.get(0),
        )
        .optional()?;
    let message: hull_core::Message =
        serde_json::from_str(&message_json.ok_or(StoreError::InvalidDecisionState)?)?;
    if message.id() != assistant_message || message.role() != Role::Assistant
        || !message.content().iter().any(|block| matches!(block, ContentBlock::ToolCall(proposal) if proposal.id() == call && proposal.name() == "project.ask_user"))
    {
        return Err(StoreError::InvalidDecisionState);
    }
    Ok(())
}

fn persist_decision_create(
    transaction: Transaction<'_>,
    input: &CreateDecisionInput,
    source: Option<DecisionSource>,
) -> Result<(), StoreError> {
    let request = &input.request;
    let decision_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM decisions WHERE decision_id=?1)",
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
        || input.owner != request.origin.requester
    {
        return Err(StoreError::InvalidDecisionState);
    }
    match request.scope {
        DecisionScope::Host => {
            crate::seat_view::validate_seat_scope(&transaction, None, request.origin.requester)?;
            for hop in &request.route {
                if let Actor::Seat(seat) = hop.holder {
                    super::validate_decision_seat(&transaction, request.scope, seat)?;
                }
            }
        }
        DecisionScope::Project(scope) => {
            crate::validate_scope_parents(&transaction, &scope)?;
            crate::validate_seat_membership(
                &transaction,
                scope.project(),
                request.origin.requester,
            )?;
            for hop in &request.route {
                if let Actor::Seat(seat) = hop.holder {
                    crate::validate_seat_membership(&transaction, scope.project(), seat)?;
                }
            }
        }
    }
    let pin = match (source.map(DecisionSource::run), request.origin.task) {
        (Some(run), Some(task)) if run_has_source_task(&transaction, run)? => Some(
            block_source_task(&transaction, request, task, input.command_id)?,
        ),
        (Some(_), Some(_)) => None,
        (Some(_), None) if request.scope == DecisionScope::Host => None,
        (Some(_), None) => return Err(StoreError::InvalidDecision),
        (None, _) => match (request.question_kind, request.origin.task) {
            (DecisionQuestionKind::ResolveBlock, Some(task)) => {
                Some(load_blocker_pin(&transaction, request, task)?)
            }
            (DecisionQuestionKind::ResolveBlock, None) => {
                return Err(StoreError::InvalidDecision);
            }
            (_, Some(task)) => {
                validate_linked_work(&transaction, request, task)?;
                None
            }
            (_, None) => None,
        },
    };
    let snapshot = DecisionSnapshot {
        request: request.clone(),
        blocker_pin: pin,
        source,
    };
    save_snapshot(&transaction, &snapshot)?;
    super::append_decision_activity(
        &transaction,
        &snapshot,
        input.actor,
        super::DecisionActivity::Opened,
    )?;
    transaction.commit()?;
    Ok(())
}

fn run_has_source_task(transaction: &Transaction<'_>, run: RunId) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT source_task_id IS NOT NULL FROM runs WHERE id=?1",
            [run.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

fn block_source_task(
    transaction: &Transaction<'_>,
    request: &hull_core::DecisionRequest,
    task: TaskId,
    _command_id: CommandId,
) -> Result<DecisionBlockerPin, StoreError> {
    validate_linked_work(transaction, request, task)?;
    let row: Option<(String, String, Option<String>)> = transaction
        .query_row(
            "SELECT owner,state,blocked_reason FROM tasks WHERE id=?1",
            [task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((owner, state, existing_reason)) = row else {
        return Err(StoreError::TaskNotFound);
    };
    if crate::parse_id::<hull_core::SeatId>(&owner)? != request.origin.requester {
        return Err(StoreError::WrongOwner);
    }
    if state != "pending" || existing_reason.is_some() {
        return Err(StoreError::WorkBlocked);
    }
    let reason = format!("Waiting for an answer to decision {}", request.id);
    let changed = transaction.execute(
        "UPDATE tasks SET blocked_reason=?2 WHERE id=?1 AND state='pending' AND blocked_reason IS NULL",
        rusqlite::params![task.to_string(), reason],
    )?;
    if changed != 1 {
        return Err(StoreError::RevisionConflict);
    }

    crate::work_activity::append_work_activity(
        transaction,
        task,
        Actor::Seat(request.origin.requester),
        crate::work_activity::WorkActivity::Blocked,
    )?;
    load_blocker_pin(transaction, request, task)
}
