use hull_core::{
    Actor, AttemptId, CommandId, DecisionHopState, DecisionId, DecisionOption, DecisionOptionId,
    DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, RunId, RunStopReason, Scope, SeatId,
    Timestamp,
};
use hull_store::StopRunWithDecisionInput;

pub(super) fn max_turns(
    scope: Scope,
    run: RunId,
    attempt: AttemptId,
    owner: SeatId,
) -> StopRunWithDecisionInput {
    let stop_id = uuid::Uuid::new_v5(&run.as_uuid(), &attempt.get().to_be_bytes());
    let command_id = CommandId::from_uuid(stop_id);
    let decision_id = DecisionId::from_uuid(stop_id);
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
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "The seat is stuck after reaching its unattended turn limit. The run is interrupted. Review the transcript and provide guidance in a new turn.".to_owned(),
        response_options: vec![DecisionOption {
            id: DecisionOptionId::from_uuid(stop_id),
            response: DecisionResponseKind::Choose,
            label: "I reviewed this stop".to_owned(),
            constraints: Vec::new(),
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    };

    StopRunWithDecisionInput {
        command_id,
        run,
        attempt,
        reason: RunStopReason::MaxTurns,
        owner,
        decision,
    }
}

#[cfg(test)]
mod tests {
    use super::max_turns;
    use hull_core::{AttemptId, DecisionQuestionKind, RunId, Scope, SeatId};

    #[test]
    fn max_turns_stop_creates_an_urgent_user_decision() {
        let owner = SeatId::new();
        let input = max_turns(
            Scope::new(hull_core::ProjectId::new(), None, None).unwrap(),
            RunId::new(),
            AttemptId::FIRST,
            owner,
        );

        assert_eq!(input.reason, hull_core::RunStopReason::MaxTurns);
        assert_eq!(input.decision.urgency, hull_core::DecisionUrgency::Urgent);
        assert_eq!(input.decision.question_kind, DecisionQuestionKind::Choose);
        assert_eq!(input.decision.route[0].holder, hull_core::Actor::User);
        assert!(input.decision.question.contains("turn limit"));
        assert!(input.decision.question.contains("new turn"));
    }
}
