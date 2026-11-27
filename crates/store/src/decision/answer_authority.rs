use super::AnswerDecisionInput;
use crate::StoreError;
use hull_core::{Actor, DecisionScope, DecisionSnapshot, DecisionSource};
use rusqlite::{OptionalExtension, Transaction, params};

pub(super) fn validate_automatic_answer(
    transaction: &Transaction<'_>,
    snapshot: &DecisionSnapshot,
    input: &AnswerDecisionInput,
    (source, owner): (DecisionSource, hull_core::SeatId),
) -> Result<(), StoreError> {
    let answer = &input.answer;
    let DecisionSource::ToolCall {
        run,
        attempt,
        assistant_message,
        call,
    } = source
    else {
        return Err(StoreError::Decision(
            crate::DecisionErrorKind::NotAuthorized,
        ));
    };
    if call.as_uuid() != answer.command.as_uuid() {
        return Err(StoreError::Decision(
            crate::DecisionErrorKind::NotAuthorized,
        ));
    }
    let record = crate::load_run(transaction, run)?;
    crate::runs::validate_live_run(transaction, &record, owner)?;
    if record.attempt != attempt
        || (snapshot.request.scope == DecisionScope::Host
            && snapshot.source.is_some_and(|source| source.run() == run))
    {
        return Err(StoreError::Decision(
            crate::DecisionErrorKind::NotAuthorized,
        ));
    }
    if snapshot.request.scope == DecisionScope::Host {
        let project = record.context.project();
        // A verified source run, not the role of the current holder, authorizes this tool call.
        if project.is_some() && (input.owner.is_some() || answer.actor != Actor::System) {
            return Err(StoreError::Decision(
                crate::DecisionErrorKind::NotAuthorized,
            ));
        }
        crate::seat_view::validate_seat_scope(transaction, project, owner)?;
    } else {
        super::validate_snapshot_scope(transaction, snapshot)?;
    }
    let message: Option<String> = transaction
        .query_row(
            "SELECT message_json FROM transcripts WHERE run_id=?1 AND attempt=?2 AND message_id=?3",
            params![
                run.to_string(),
                attempt.get(),
                assistant_message.to_string()
            ],
            |row| row.get(0),
        )
        .optional()?;
    let message: hull_core::Message = serde_json::from_str(&message.ok_or(
        StoreError::Decision(crate::DecisionErrorKind::NotAuthorized),
    )?)?;
    if message.id() == assistant_message && message.role() == hull_core::Role::Assistant
        && message.content().iter().any(|block| {
            matches!(block, hull_core::ContentBlock::ToolCall(proposal) if proposal.id() == call && proposal.name() == "answer_decision" && answer_matches_call(proposal.arguments(), answer, snapshot))
        })
    {
        Ok(())
    } else {
        Err(StoreError::Decision(crate::DecisionErrorKind::NotAuthorized))
    }
}

fn answer_matches_call(
    arguments: &serde_json::Value,
    answer: &hull_core::DecisionAnswer,
    snapshot: &DecisionSnapshot,
) -> bool {
    if arguments.as_object().is_none_or(|object| object.len() != 5)
        || arguments.get("project_id") != Some(&serde_json::json!(snapshot.request.scope.project()))
        || arguments
            .get("decision_id")
            .and_then(serde_json::Value::as_str)
            != Some(answer.decision.to_string().as_str())
        || arguments
            .get("option_id")
            .and_then(serde_json::Value::as_str)
            != Some(answer.selected_option.to_string().as_str())
        || arguments.get("basis").and_then(serde_json::Value::as_str) != answer.note.as_deref()
    {
        return false;
    }
    let value = arguments.get("answer").and_then(serde_json::Value::as_str);
    match &answer.payload {
        hull_core::DecisionResponsePayload::Choose {
            value: hull_core::DecisionValue::Text(text),
        }
        | hull_core::DecisionResponsePayload::ResolveBlock { answer: text } => {
            value == Some(text.as_str())
        }
        hull_core::DecisionResponsePayload::Reject { reason: Some(text) } => {
            value == Some(text.as_str())
        }
        hull_core::DecisionResponsePayload::Approve
        | hull_core::DecisionResponsePayload::Defer { until: None } => snapshot
            .request
            .response_options
            .iter()
            .find(|option| option.id == answer.selected_option)
            .is_some_and(|option| value == Some(option.label.as_str())),
        _ => false,
    }
}
