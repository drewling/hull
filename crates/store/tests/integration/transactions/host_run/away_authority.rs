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

fn append_answer_call(store: &Store, run: RunId, call: ToolCallId) {
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            &Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::ToolCall(
                    ToolCall::new(call, "answer_decision", serde_json::json!({})).unwrap(),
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
}

fn reject_project_authority(
    store: &Store,
    directory: &TempDir,
    input: &hull_store::AnswerDecisionInput,
    call: ToolCallId,
) {
    let project = super::super::create_project(store, directory.path());
    let project_owner = SeatId::new();
    let (_, _, project_run) = super::super::create_run(store, project, project_owner);
    store.begin_run(&project_run).unwrap();
    append_answer_call(store, project_run.id, call);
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
}

fn begin_triage(store: &Store, decision: &HostDecision, call: ToolCallId) -> RunId {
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
    append_answer_call(store, triage, call);
    triage
}

#[test]
fn automatic_host_answer_requires_away_and_live_other_host_run_with_recorded_call() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let decision = create_host_tool_decision(&store);
    let call = ToolCallId::new();
    let input = automatic_answer(&decision, call);
    append_answer_call(&store, decision.run, call);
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
    let triage = begin_triage(&store, &decision, call);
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
    reject_project_authority(&store, &directory, &input, call);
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
