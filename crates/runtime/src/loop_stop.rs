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
        review_links: Vec::new(),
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
    use super::repeated_tool_failure;
    use hull_core::{
        AttemptId, DecisionQuestionKind, DecisionResponseKind, OwnerFence, RunId, Scope, SeatId,
    };

    #[test]
    fn repeated_failure_stop_is_an_acknowledgement_not_a_resume_action() {
        let owner = SeatId::new();
        let input = repeated_tool_failure(
            Scope::new(hull_core::ProjectId::new(), None, None).unwrap(),
            RunId::new(),
            AttemptId::new(),
            owner,
            OwnerFence::new(owner, hull_core::Generation::new(1).unwrap()),
        );

        assert_eq!(input.reason, hull_core::RunStopReason::LoopDetected);
        assert_eq!(input.decision.question_kind, DecisionQuestionKind::Choose);
        assert_eq!(input.decision.route.len(), 1);
        assert_eq!(input.decision.route[0].holder, hull_core::Actor::User);
        assert_eq!(input.decision.response_options.len(), 1);
        assert_eq!(
            input.decision.response_options[0].response,
            DecisionResponseKind::Choose
        );
        assert!(input.decision.question.contains("does not resume the run"));
        assert!(
            !input.decision.response_options[0]
                .label
                .to_lowercase()
                .contains("resume")
        );
    }
}
