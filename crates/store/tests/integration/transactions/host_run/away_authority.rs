use super::*;
use hull_core::{
    Actor, AnswerOrigin, AttemptId, AwayIntervalId, AwayPolicyRevision, ContentBlock,
    DecisionAnswer, DecisionResponsePayload, DecisionRevision, DecisionValue, Message, MessageId,
    PresenceMode, Role, SetPresenceInput, ToolCall, ToolCallId, WakeId,
};

fn automatic_answer(decision: &HostDecision, call: ToolCallId) -> hull_store::AnswerDecisionInput {
    hull_store::AnswerDecisionInput {
        answer: DecisionAnswer {
            decision: decision.id,
            expected_revision: DecisionRevision::FIRST,
            command: CommandId::from_uuid(call.as_uuid()),
            actor: Actor::System,
            origin: AnswerOrigin::Automatic {
                delegating_authority: Actor::User,
            },
            selected_option: decision.option,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Use the proposed option".into()),
            },
            proposal: None,
            note: Some("User preference".into()),
        },
        owner: None,
        continuation_wake: Some(WakeId::new()),
    }
}

fn append_answer_call(
    store: &Store,
    run: RunId,
    call: ToolCallId,
    input: &hull_store::AnswerDecisionInput,
) {
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            &Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::ToolCall(
                    ToolCall::new(
                        call,
                        "answer_decision",
                        serde_json::json!({
                            "project_id": null,
                            "decision_id": input.answer.decision,
                            "option_id": input.answer.selected_option,
                            "answer": "Use the proposed option",
                            "basis": "User preference"
                        }),
                    )
                    .unwrap(),
                )],
            ),
        )
        .unwrap();
}

fn reject_forged_authority(
    store: &Store,
    decision: &HostDecision,
    triage: RunId,
    input: &hull_store::AnswerDecisionInput,
) {
    assert!(
        store
            .answer_decision_from_host_run(input.clone(), triage, AttemptId::FIRST, SeatId::new())
            .is_err()
    );
    assert!(
        store
            .answer_decision_from_host_run(
                input.clone(),
                triage,
                AttemptId::FIRST.next().unwrap(),
                decision.owner
            )
            .is_err()
    );
    let forged = automatic_answer(decision, ToolCallId::new());
    assert!(
        store
            .answer_decision_from_host_run(forged, triage, AttemptId::FIRST, decision.owner)
            .is_err()
    );
    let mut changed = input.clone();
    changed.answer.note = Some("Different basis".into());
    assert!(
        store
            .answer_decision_from_host_run(changed, triage, AttemptId::FIRST, decision.owner)
            .is_err()
    );
    let mut changed = input.clone();
    changed.answer.payload = DecisionResponsePayload::Choose {
        value: DecisionValue::Text("Different answer".into()),
    };
    assert!(
        store
            .answer_decision_from_host_run(changed, triage, AttemptId::FIRST, decision.owner)
            .is_err()
    );
    let mut changed = input.clone();
    changed.answer.origin = AnswerOrigin::Manual;
    changed.answer.actor = Actor::User;
    assert!(
        store
            .answer_decision_from_host_run(changed, triage, AttemptId::FIRST, decision.owner)
            .is_err()
    );
}

fn reject_project_authority(
    store: &Store,
    directory: &TempDir,
    input: &hull_store::AnswerDecisionInput,
    call: ToolCallId,
    triage: RunId,
) {
    let project = super::super::create_project(store, directory.path());
    let project_owner = SeatId::new();
    let (_, _, project_run) = super::super::create_run(store, project, project_owner);
    store.begin_run(&project_run).unwrap();
    append_answer_call(store, project_run.id, call, input);
    assert!(
        store
            .answer_decision_from_host_run(
                input.clone(),
                project_run.id,
                AttemptId::FIRST,
                project_owner
            )
            .is_err()
    );
    let project_decision = hull_core::DecisionId::new();
    let option = hull_core::DecisionOptionId::new();
    let mut request = host_decision_request(project_decision, project_owner, option);
    request.scope = hull_core::DecisionScope::Project(hull_core::Scope::of_project(project));
    store
        .create_decision(hull_store::CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(project_owner),
            owner: project_owner,
            request,
        })
        .unwrap();
    let mut changed = input.clone();
    changed.answer.decision = project_decision;
    changed.answer.selected_option = option;
    changed.continuation_wake = None;
    assert!(
        store
            .answer_decision_from_host_run(changed, triage, AttemptId::FIRST, SeatId::HULL_LEAD)
            .is_err()
    );
}

fn another_host_question(
    store: &Store,
    first: &HostDecision,
) -> (HostDecision, hull_core::DecisionOptionId) {
    let id = hull_core::DecisionId::new();
    let option = hull_core::DecisionOptionId::new();
    let alternative = hull_core::DecisionOptionId::new();
    let mut request = host_decision_request(id, first.owner, option);
    let mut other = request.response_options[0].clone();
    other.id = alternative;
    request.response_options.push(other);
    let source = host_tool_call_source(store, first.run, id);
    store
        .create_decision_for_run(hull_store::CreateDecisionForRunInput {
            command_id: CommandId::new(),
            source,
            actor: Actor::Seat(first.owner),
            owner: first.owner,
            request,
        })
        .unwrap();
    (
        HostDecision {
            run: first.run,
            id,
            option,
            owner: first.owner,
        },
        alternative,
    )
}

#[test]
fn host_answer_call_cannot_be_retargeted_to_another_valid_decision_or_option() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let first = create_host_tool_decision(&store);
    let (second, alternative) = another_host_question(&store, &first);
    let call = ToolCallId::new();
    let input = automatic_answer(&second, call);
    let triage = begin_triage(&store, &second, call, &input);
    store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .unwrap();
    let mut wrong_decision = input.clone();
    wrong_decision.answer.decision = first.id;
    wrong_decision.answer.selected_option = first.option;
    assert!(
        store
            .answer_decision_from_host_run(wrong_decision, triage, AttemptId::FIRST, second.owner)
            .is_err()
    );
    let mut wrong_option = input.clone();
    wrong_option.answer.selected_option = alternative;
    assert!(
        store
            .answer_decision_from_host_run(wrong_option, triage, AttemptId::FIRST, second.owner)
            .is_err()
    );
    store
        .answer_decision_from_host_run(input, triage, AttemptId::FIRST, second.owner)
        .unwrap();
}

fn begin_triage(
    store: &Store,
    decision: &HostDecision,
    call: ToolCallId,
    input: &hull_store::AnswerDecisionInput,
) -> RunId {
    store
        .finish_run(
            decision.run,
            hull_core::RunState::Completed,
            decision.owner,
            None,
        )
        .unwrap();
    let triage = RunId::new();
    store
        .begin_run(&NewRun {
            id: triage,
            target: RunTarget::Host,
            seat: decision.owner,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    append_answer_call(store, triage, call, input);
    triage
}

#[test]
fn automatic_host_answer_requires_away_and_live_other_host_run_with_recorded_call() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let decision = create_host_tool_decision(&store);
    let call = ToolCallId::new();
    let input = automatic_answer(&decision, call);
    append_answer_call(&store, decision.run, call, &input);
    assert!(
        store.answer_decision(input.clone()).is_err(),
        "unbound system answer must fail"
    );
    assert!(
        store
            .answer_decision_from_host_run(
                input.clone(),
                decision.run,
                AttemptId::FIRST,
                decision.owner
            )
            .is_err(),
        "source run cannot answer its own question"
    );
    let triage = begin_triage(&store, &decision, call, &input);
    assert!(
        store
            .answer_decision_from_host_run(input.clone(), triage, AttemptId::FIRST, decision.owner)
            .is_err(),
        "Away off must fail"
    );
    store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .unwrap();
    reject_forged_authority(&store, &decision, triage, &input);
    reject_project_authority(&store, &directory, &input, call, triage);
    store
        .answer_decision_from_host_run(input.clone(), triage, AttemptId::FIRST, decision.owner)
        .unwrap();
    store
        .answer_decision_from_host_run(input, triage, AttemptId::FIRST, decision.owner)
        .unwrap();
    let wakes = store
        .pending_host_wakes_due_page(hull_core::Timestamp::now(), None, 10)
        .unwrap();
    assert_eq!(wakes.wakes.len(), 1);
}
