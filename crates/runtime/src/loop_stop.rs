use hull_core::{
    Actor, AttemptId, CommandId, DecisionHopState, DecisionId, DecisionOption, DecisionOptionId,
    DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, OwnerFence, RunId, RunStopReason, Scope,
    SeatId, Timestamp,
};
use hull_store::StopRunWithDecisionInput;

pub(super) fn repeated_tool_failure(
    scope: Scope,
    run: RunId,
    attempt: AttemptId,
    owner: SeatId,
    fence: OwnerFence,
) -> StopRunWithDecisionInput {
    let command_id = CommandId::from_uuid(attempt.as_uuid());
    let decision_id = DecisionId::from_uuid(attempt.as_uuid());
    let now = Timestamp::now();
    let decision = DecisionRequest {
        id: decision_id,
        revision: DecisionRevision::FIRST,
        scope,
        created_at: now,
        origin: DecisionOrigin {
            task: None,
            obligation: None,
            requester: owner,
            requester_generation: fence.generation,
        },
        route: vec![DecisionRouteHop {
            holder: Actor::User,
            entered_at: now,
            state: DecisionHopState::Current,
        }],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Urgent,
        blocked: hull_core::BlockedWorkContext {
            count: 0,
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "A repeated identical tool call was blocked after five matching failures. The run is interrupted. Review the seat transcript to diagnose the failure. Answering this item only acknowledges the stop and does not resume the run; an explicit retry action is not available here yet.".to_owned(),
        response_options: vec![DecisionOption {
            id: DecisionOptionId::from_uuid(attempt.as_uuid()),
            response: DecisionResponseKind::Choose,
            label: "I reviewed this stop".to_owned(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
    };

    StopRunWithDecisionInput {
        command_id,
        run,
        attempt,
        reason: RunStopReason::LoopDetected,
        fence,
        decision,
    }
}

#[cfg(test)]
mod tests {
    
    


}
