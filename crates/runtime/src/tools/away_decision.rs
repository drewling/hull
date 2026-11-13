use hull_core::{
    Actor, AnswerOrigin, CommandId, ContentBlock, DecisionAnswer, DecisionId, DecisionOptionId,
    DecisionResponseKind, DecisionResponsePayload, DecisionSnapshot, DecisionValue, ProjectId,
    SeatId, ToolCall, ToolOutcome, WakeId,
};
use serde::Deserialize;

use super::tool_error;
use crate::{DecisionReadContext, Runtime, ToolExecutionContext};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    project_id: ProjectId,
    decision_id: DecisionId,
    option_id: DecisionOptionId,
    answer: String,
    basis: String,
}

pub(super) async fn answer(
    runtime: &Runtime,
    context: &ToolExecutionContext,
    call: &ToolCall,
) -> ToolOutcome {
    if context.run.project().is_some() || context.run.owner != SeatId::HULL_LEAD {
        return tool_error(
            "not_authorized",
            "Only the Hull lead can answer an Away decision.",
        );
    }
    let Ok(input) = serde_json::from_value::<Arguments>(call.arguments().clone()) else {
        return tool_error(
            "invalid_answer",
            "Provide the project, decision, option, answer and basis.",
        );
    };
    if input.answer.trim().is_empty()
        || input.answer.len() > 4096
        || input.basis.trim().is_empty()
        || input.basis.len() > 2048
    {
        return tool_error(
            "invalid_answer",
            "Provide a short answer and a nonempty basis.",
        );
    }
    let Ok(read) = DecisionReadContext::for_local_user(vec![input.project_id]) else {
        return tool_error("invalid_answer", "The project is invalid.");
    };
    let Ok(Some(record)) = runtime
        .get_decision(&read, input.project_id, input.decision_id)
        .await
    else {
        return tool_error("unavailable", "The decision is no longer available.");
    };
    let snapshot = record.snapshot;
    if snapshot.request.state == hull_core::DecisionState::Answered {
        return ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "This decision is already answered; do not answer it again.".into(),
            }],
        };
    }
    let answer = match build_answer(&snapshot, input, call) {
        Ok(answer) => answer,
        Err(outcome) => return outcome,
    };
    match runtime.answer_decision(answer).await {
        Ok(()) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "The decision was recorded; its continuation is queued when needed.".into(),
            }],
        },
        Err(_) => tool_error(
            "answer_not_confirmed",
            "The decision could not be confirmed. Check the Inbox before trying again.",
        ),
    }
}

fn build_answer(
    snapshot: &DecisionSnapshot,
    input: Arguments,
    call: &ToolCall,
) -> Result<hull_store::AnswerDecisionInput, ToolOutcome> {
    let Some(option) = snapshot
        .request
        .response_options
        .iter()
        .find(|option| option.id == input.option_id)
    else {
        return Err(tool_error(
            "invalid_answer",
            "The option is not part of this decision.",
        ));
    };
    let payload = match option.response {
        DecisionResponseKind::Choose => DecisionResponsePayload::Choose {
            value: DecisionValue::Text(option.label.clone()),
        },
        DecisionResponseKind::ResolveBlock => DecisionResponsePayload::ResolveBlock {
            answer: input.answer,
        },
        _ => {
            return Err(tool_error(
                "invalid_answer",
                "Leave this decision in the Inbox for the user.",
            ));
        }
    };
    let needs_wake = snapshot.blocker_pin.is_some()
        || (snapshot.source_run.is_some() && snapshot.request.origin.task.is_some());
    let wake = needs_wake.then(|| {
        WakeId::from_uuid(uuid::Uuid::new_v5(
            &call.id().as_uuid(),
            b"away-decision-wake",
        ))
    });
    let answer = DecisionAnswer {
        decision: input.decision_id,
        expected_revision: snapshot.request.revision,
        command: CommandId::from_uuid(call.id().as_uuid()),
        actor: Actor::System,
        origin: AnswerOrigin::Automatic {
            delegating_authority: Actor::User,
        },
        selected_option: input.option_id,
        payload,
        proposal: snapshot.request.proposal.clone(),
        note: Some(input.basis),
    };
    Ok(hull_store::AnswerDecisionInput {
        answer,
        owner: None,
        continuation_wake: wake,
    })
}
