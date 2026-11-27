use super::{
    CreateDecisionForRunInput, CreateDecisionInput, insert_snapshot, load_blocker_pin,
    validate_linked_work,
};
use crate::{Store, StoreError};
use hull_core::{
    Actor, ContentBlock, DecisionBlockerPin, DecisionHopState, DecisionQuestionKind,
    DecisionRevision, DecisionScope, DecisionSnapshot, DecisionSource, DecisionState, Role,
    RunTarget, TaskId,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior};

impl Store {
    /// Persists a validated first decision request and its immutable blocker pin.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid request state, project/work scope, actor/owner, or persistence.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "A decision command is submitted as one owned request at the Store boundary."
    )]
    pub fn create_decision(&self, input: CreateDecisionInput) -> Result<(), StoreError> {
        create_decision_inner(self, &input, None)
    }

    /// Persists a decision only while the exact asking attempt is still active for its owner.
    ///
    /// # Errors
    ///
    /// Returns an error for stale run or owner authority, invalid decision state, or persistence.
    pub fn create_decision_for_run(
        &self,
        input: CreateDecisionForRunInput,
    ) -> Result<(), StoreError> {
        let source = input.source;
        let ordinary = CreateDecisionInput {
            actor: input.actor,
            owner: input.owner,
            request: input.request,
        };
        create_decision_inner(self, &ordinary, Some(source))
    }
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
        return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState));
    };
    let record = crate::load_run(transaction, run)?;
    crate::runs::validate_live_run(transaction, &record, input.owner)?;
    if record.attempt != attempt
        || input.actor != Actor::Seat(input.owner)
        || input.request.origin.requester != input.owner
        || input.request.id.as_uuid() != call.as_uuid()
    {
        return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState));
    }
    match (
        record.context.target,
        input.request.scope,
        input.request.origin.task,
    ) {
        (RunTarget::Host, DecisionScope::Host, None) => {
            crate::seat_view::validate_seat_scope(transaction, None, input.owner)?;
        }
        (RunTarget::Project { project, .. }, DecisionScope::Project(scope), origin_task)
            if origin_task == record.source_task_id
                && scope == hull_core::Scope::of_project(project) =>
        {
            crate::validate_scope_parents(transaction, &scope)?;
            crate::validate_seat_membership(transaction, project, input.owner)?;
        }
        _ => return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState)),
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
    let message: hull_core::Message = serde_json::from_str(
        &message_json.ok_or(StoreError::Decision(crate::DecisionErrorKind::InvalidState))?,
    )?;
    if message.id() != assistant_message || message.role() != Role::Assistant
        || !message.content().iter().any(|block| matches!(block, ContentBlock::ToolCall(proposal) if proposal.id() == call && proposal.name() == "project.ask_user"))
    {
        return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState));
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
        return Err(StoreError::Decision(
            crate::DecisionErrorKind::AlreadyExists,
        ));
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
        return Err(StoreError::Decision(crate::DecisionErrorKind::InvalidState));
    }
    match request.scope {
        DecisionScope::Host => {
            if source.is_none() {
                crate::seat_view::validate_seat_scope(
                    &transaction,
                    None,
                    request.origin.requester,
                )?;
            }
            for hop in &request.route {
                if let Actor::Seat(seat) = hop.holder {
                    super::validate_decision_seat(&transaction, request.scope, seat)?;
                }
            }
        }
        DecisionScope::Project(scope) => {
            if source.is_none() {
                crate::validate_scope_parents(&transaction, &scope)?;
                crate::validate_seat_membership(
                    &transaction,
                    scope.project(),
                    request.origin.requester,
                )?;
            }
            for hop in &request.route {
                if let Actor::Seat(seat) = hop.holder {
                    crate::validate_seat_membership(&transaction, scope.project(), seat)?;
                }
            }
        }
    }
    let pin = match (source, request.origin.task) {
        // Run authority already requires the origin task to match the persisted source task.
        (Some(_), Some(task)) => Some(block_source_task(&transaction, request, task)?),
        (Some(_), None) => None,
        (None, _) => match (request.question_kind, request.origin.task) {
            (DecisionQuestionKind::ResolveBlock, Some(task)) => {
                Some(load_blocker_pin(&transaction, request, task)?)
            }
            (DecisionQuestionKind::ResolveBlock, None) => {
                return Err(StoreError::Decision(
                    crate::DecisionErrorKind::InvalidPayload,
                ));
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
        away_triage: None,
        ambiguous_triage_messages: Vec::new(),
    };
    insert_snapshot(&transaction, &snapshot)?;
    super::append_decision_activity(
        &transaction,
        &snapshot,
        input.actor,
        super::DecisionActivity::Opened,
    )?;
    transaction.commit()?;
    Ok(())
}

fn block_source_task(
    transaction: &Transaction<'_>,
    request: &hull_core::DecisionRequest,
    task: TaskId,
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
        return Err(StoreError::Work(crate::WorkErrorKind::TaskNotFound));
    };
    if crate::parse_id::<hull_core::SeatId>(&owner)? != request.origin.requester {
        return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
    }
    if state != "pending" || existing_reason.is_some() {
        return Err(StoreError::Work(crate::WorkErrorKind::Blocked));
    }
    let reason = format!("Waiting for an answer to decision {}", request.id);
    transaction.execute(
        "UPDATE tasks SET blocked_reason=?2 WHERE id=?1",
        rusqlite::params![task.to_string(), reason],
    )?;

    crate::work_activity::append_work_activity(
        transaction,
        task,
        Actor::Seat(request.origin.requester),
        crate::work_activity::WorkActivity::Blocked,
    )?;
    Ok(DecisionBlockerPin {
        task,
        owner: request.origin.requester,
    })
}
