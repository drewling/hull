use super::{CliError, Runtime, json_error, parse_id};
use hull_core::{
    Actor, AnswerOrigin, CommandId, DecisionAnswer, DecisionId, DecisionOptionId,
    DecisionResponseKind, DecisionResponsePayload, DecisionValue, ProjectId, WakeId,
};
use hull_runtime::AnswerDecisionInput;
use hull_runtime::{DecisionInboxFilter, DecisionReadContext, ManualAnswerLearningStatus};
use serde_json::{Value, json};

pub(super) async fn inbox(runtime: &Runtime, project: ProjectId) -> Result<Value, CliError> {
    let context = DecisionReadContext::for_local_user(vec![project])?;
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 100)
        .await?;
    serde_json::to_value(page).map_err(|error| json_error(&error))
}

pub(super) async fn answer_inbox(
    runtime: &Runtime,
    project: ProjectId,
    decision_id: &str,
    option_id: &str,
    response: Option<&str>,
) -> Result<Value, CliError> {
    let decision_id = parse_id::<DecisionId>(decision_id, "decision")?;
    let option_id = parse_id::<DecisionOptionId>(option_id, "option")?;
    let context = DecisionReadContext::for_local_user(vec![project])?;
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 100)
        .await?;
    let decision = page
        .decisions
        .iter()
        .find(|item| item.request.id == decision_id)
        .ok_or_else(|| CliError("decision is not waiting in this project's inbox".into()))?;
    let option = decision
        .request
        .response_options
        .iter()
        .find(|item| item.id == option_id)
        .ok_or_else(|| CliError("option does not belong to this decision".into()))?;
    let payload = match option.response {
        DecisionResponseKind::Choose => DecisionResponsePayload::Choose {
            value: DecisionValue::Text(
                response
                    .ok_or_else(|| CliError("this option needs a response value".into()))?
                    .to_owned(),
            ),
        },
        DecisionResponseKind::Approve => DecisionResponsePayload::Approve,
        DecisionResponseKind::Reject => DecisionResponsePayload::Reject {
            reason: response.map(str::to_owned),
        },
        DecisionResponseKind::Defer => DecisionResponsePayload::Defer { until: None },
        DecisionResponseKind::ResolveBlock => DecisionResponsePayload::ResolveBlock {
            answer: response
                .ok_or_else(|| CliError("this option needs an answer".into()))?
                .to_owned(),
        },
    };
    let command = CommandId::new();
    let answer = DecisionAnswer {
        decision: decision_id,
        expected_revision: decision.request.revision,
        command,
        actor: Actor::User,
        origin: AnswerOrigin::Manual,
        selected_option: option_id,
        payload,
        proposal: decision.request.proposal.clone(),
        note: None,
    };
    let continuation_wake = (decision.blocker_pin.is_some()
        || (decision.source_run.is_some() && decision.request.origin.task.is_some())
        || matches!(
            &answer.payload,
            DecisionResponsePayload::ResolveBlock { .. }
        ))
    .then(WakeId::new);
    let learning = runtime
        .answer_decision_with_learning(AnswerDecisionInput {
            answer,
            owner: None,
            continuation_wake,
        })
        .await?;
    let learning = match learning {
        ManualAnswerLearningStatus::NotApplicable => "not_applicable",
        ManualAnswerLearningStatus::Disabled => "disabled",
        ManualAnswerLearningStatus::Drained => "drained",
        ManualAnswerLearningStatus::Unavailable => "unavailable",
    };
    Ok(json!({ "decision": decision_id, "answered": true, "learning": learning }))
}
