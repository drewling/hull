use hull_core::*;
use hull_runtime::AnswerDecisionInput;

pub(crate) fn fixture() -> (DecisionSnapshot, AnswerDecisionInput) {
    let now = Timestamp::now();
    let id = DecisionId::new();
    let option = DecisionOptionId::new();
    let snapshot = DecisionSnapshot {
        request: DecisionRequest {
            id,
            revision: DecisionRevision::FIRST,
            scope: Scope::new(ProjectId::new(), None, None).unwrap(),
            created_at: now,
            origin: DecisionOrigin {
                task: None,
                obligation: None,
                requester: SeatId::new(),
            },
            route: vec![DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Current,
            }],
            current_hop: Some(0),
            state: DecisionState::Open,
            urgency: DecisionUrgency::Normal,
            blocked: BlockedWorkContext {
                count: 0,
                items: vec![],
                summary: String::new(),
            },
            question_kind: DecisionQuestionKind::Choose,
            question: "Choose a route".into(),
            response_options: vec![DecisionOption {
                id: option,
                response: DecisionResponseKind::Choose,
                label: "Keep".into(),
                constraints: vec![],
                action: None,
            }],
            evidence: vec![],
            proposal: None,
            review_links: Vec::new(),
        },
        blocker_pin: None,
        source_run: None,
    };
    let input = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision: id,
            expected_revision: DecisionRevision::FIRST,
            command: CommandId::new(),
            actor: Actor::User,
            origin: AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Keep".into()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: None,
    };
    (snapshot, input)
}
