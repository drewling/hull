use super::*;
use hull_core::{
    Actor, AnswerOrigin, AttemptId, AwayIntervalId, AwayPolicyRevision, ContentBlock,
    DecisionAnswer, DecisionResponsePayload, DecisionSource, DecisionValue, Message, MessageId,
    PresenceMode, Role, SetPresenceInput, ToolCall, ToolCallId, WakeId,
};

fn automatic_answer(decision: &HostDecision, call: ToolCallId) -> hull_store::AnswerDecisionInput {
    hull_store::AnswerDecisionInput {
        answer: DecisionAnswer {
            decision: decision.id,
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
) -> DecisionSource {
    let message =
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(
        ToolCall::new(call, "answer_decision", serde_json::json!({
            "project_id": null, "decision_id": input.answer.decision,
            "option_id": input.answer.selected_option, "answer": "Use the proposed option",
            "basis": "User preference"
        })).unwrap(),
    )],
        );
    store
        .append_transcript(run, AttemptId::FIRST, &message)
        .unwrap();
    DecisionSource::ToolCall {
        run,
        attempt: AttemptId::FIRST,
        assistant_message: message.id(),
        call,
    }
}

fn reject_forged_authority(
    store: &Store,
    decision: &HostDecision,
    source: DecisionSource,
    input: &hull_store::AnswerDecisionInput,
) {
    assert!(
        store
            .answer_decision_from_host_run(input.clone(), source, SeatId::new())
            .is_err()
    );
    let DecisionSource::ToolCall {
        run,
        assistant_message,
        call,
        ..
    } = source
    else {
        panic!("tool call")
    };
    let stale = DecisionSource::ToolCall {
        run,
        attempt: AttemptId::FIRST.next().unwrap(),
        assistant_message,
        call,
    };
    assert!(
        store
            .answer_decision_from_host_run(input.clone(), stale, decision.owner)
            .is_err()
    );
    let forged = automatic_answer(decision, ToolCallId::new());
    assert!(
        store
            .answer_decision_from_host_run(forged, source, decision.owner)
            .is_err()
    );
    let mut changed = input.clone();
    changed.answer.note = Some("Different basis".into());
    assert!(
        store
            .answer_decision_from_host_run(changed, source, decision.owner)
            .is_err()
    );
    let mut changed = input.clone();
    changed.answer.payload = DecisionResponsePayload::Choose {
        value: DecisionValue::Text("Different answer".into()),
    };
    assert!(
        store
            .answer_decision_from_host_run(changed, source, decision.owner)
            .is_err()
    );
    let mut changed = input.clone();
    changed.answer.origin = AnswerOrigin::Manual;
    changed.answer.actor = Actor::User;
    assert!(
        store
            .answer_decision_from_host_run(changed, source, decision.owner)
            .is_err()
    );
}

fn reject_project_authority(
    store: &Store,
    directory: &TempDir,
    input: &hull_store::AnswerDecisionInput,
    source: DecisionSource,
) {
    let project = super::super::create_project(store, directory.path());
    let project_owner = SeatId::new();
    let _ = super::super::create_run(store, project, project_owner);
    let project_decision = hull_core::DecisionId::new();
    let option = hull_core::DecisionOptionId::new();
    let mut request = host_decision_request(project_decision, project_owner, option);
    request.scope = hull_core::DecisionScope::Project(hull_core::Scope::of_project(project));
    store
        .create_decision(hull_store::CreateDecisionInput {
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
            .answer_decision_from_host_run(changed, source, SeatId::HULL_LEAD)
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

fn begin_triage(
    store: &Store,
    decision: &HostDecision,
    call: ToolCallId,
    input: &hull_store::AnswerDecisionInput,
) -> DecisionSource {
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
    append_answer_call(store, triage, call, input)
}

fn enable_away(store: &Store) {
    store
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .unwrap();
}

#[test]
fn host_answer_call_cannot_be_retargeted_to_another_valid_decision_or_option() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let first = create_host_tool_decision(&store);
    let (second, alternative) = another_host_question(&store, &first);
    let call = ToolCallId::new();
    let input = automatic_answer(&second, call);
    let source = begin_triage(&store, &second, call, &input);
    enable_away(&store);
    let mut changed = input.clone();
    changed.answer.decision = first.id;
    changed.answer.selected_option = first.option;
    assert!(
        store
            .answer_decision_from_host_run(changed, source, second.owner)
            .is_err()
    );
    let mut changed = input.clone();
    changed.answer.selected_option = alternative;
    assert!(
        store
            .answer_decision_from_host_run(changed, source, second.owner)
            .is_err()
    );
    store
        .answer_decision_from_host_run(input, source, second.owner)
        .unwrap();
}

#[test]
fn host_answer_authority_binds_current_assistant_message_not_earlier_reused_call_id() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let decision = create_host_tool_decision(&store);
    let call = ToolCallId::new();
    let input = automatic_answer(&decision, call);
    let earlier = begin_triage(&store, &decision, call, &input);
    enable_away(&store);
    let mut changed = input.clone();
    changed.answer.note = Some("Other basis".into());
    let current_message =
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(
        ToolCall::new(call, "answer_decision", serde_json::json!({
            "project_id": null, "decision_id": decision.id, "option_id": decision.option,
            "answer": "Use the proposed option", "basis": "Other basis"
        })).unwrap(),
    )],
        );
    store
        .append_transcript(earlier.run(), AttemptId::FIRST, &current_message)
        .unwrap();
    let current = DecisionSource::ToolCall {
        run: earlier.run(),
        attempt: AttemptId::FIRST,
        assistant_message: current_message.id(),
        call,
    };
    assert!(
        store
            .answer_decision_from_host_run(input, current, decision.owner)
            .is_err()
    );
    store
        .answer_decision_from_host_run(changed, current, decision.owner)
        .unwrap();
}

#[test]
fn project_automatic_answer_binds_recorded_call_to_decision_project() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = super::super::create_project(&store, directory.path());
    let other = super::super::create_project(&store, directory.path());
    let owner = SeatId::new();
    let (_, _, run) = super::super::create_run(&store, project, owner);
    store.begin_run(&run).unwrap();
    let decision = HostDecision {
        run: run.id,
        id: hull_core::DecisionId::new(),
        option: hull_core::DecisionOptionId::new(),
        owner,
    };
    let mut request = host_decision_request(decision.id, owner, decision.option);
    request.scope = hull_core::DecisionScope::Project(hull_core::Scope::of_project(project));
    request.route[0].holder = Actor::Seat(owner);
    store
        .create_decision(hull_store::CreateDecisionInput {
            actor: Actor::Seat(owner),
            owner,
            request,
        })
        .unwrap();
    enable_away(&store);
    let call = ToolCallId::new();
    let mut input = automatic_answer(&decision, call);
    input.continuation_wake = None;
    let append = |target| {
        let message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(
            ToolCall::new(call, "answer_decision", serde_json::json!({
                "project_id": target, "decision_id": decision.id, "option_id": decision.option,
                "answer": "Use the proposed option", "basis": "User preference"
            })).unwrap(),
        )],
        );
        store
            .append_transcript(run.id, AttemptId::FIRST, &message)
            .unwrap();
        DecisionSource::ToolCall {
            run: run.id,
            attempt: AttemptId::FIRST,
            assistant_message: message.id(),
            call,
        }
    };
    let wrong = append(other);
    assert!(matches!(
        store.answer_project_decision_from_run(input.clone(), wrong, owner),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotAuthorized
        ))
    ));
    let correct = append(project);
    store
        .answer_project_decision_from_run(input, correct, owner)
        .unwrap();
}

#[test]
fn project_seat_answers_user_held_host_question_once_while_away() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let decision = create_host_tool_decision(&store);
    let call = ToolCallId::new();
    let input = automatic_answer(&decision, call);
    let project = super::super::create_project(&store, directory.path());
    let owner = SeatId::new();
    let (_, _, run) = super::super::create_run(&store, project, owner);
    store.begin_run(&run).unwrap();
    let source = append_answer_call(&store, run.id, call, &input);
    assert!(
        store
            .answer_decision_from_host_run(input.clone(), source, owner)
            .is_err()
    );
    enable_away(&store);
    assert!(
        store
            .answer_decision_from_host_run(input.clone(), source, SeatId::new())
            .is_err()
    );
    let DecisionSource::ToolCall {
        run,
        assistant_message,
        call,
        ..
    } = source
    else {
        panic!("tool call")
    };
    let stale = DecisionSource::ToolCall {
        run,
        assistant_message,
        call,
        attempt: AttemptId::FIRST.next().unwrap(),
    };
    assert!(
        store
            .answer_decision_from_host_run(input.clone(), stale, owner)
            .is_err()
    );
    let mut changed = input.clone();
    changed.answer.note = Some("Different basis".into());
    assert!(
        store
            .answer_decision_from_host_run(changed, source, owner)
            .is_err()
    );
    store
        .answer_decision_from_host_run(input.clone(), source, owner)
        .unwrap();
    store
        .answer_decision_from_host_run(input, source, owner)
        .unwrap();
    let wakes = store
        .pending_host_wakes_due_page(hull_core::Timestamp::now(), None, 10)
        .unwrap();
    assert_eq!(wakes.wakes.len(), 1);
}

#[test]
fn project_seat_that_left_its_project_cannot_answer_host_question() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let decision = create_host_tool_decision(&store);
    let call = ToolCallId::new();
    let input = automatic_answer(&decision, call);
    let project = super::super::create_project(&store, directory.path());
    let other_project = super::super::create_project(&store, directory.path());
    let owner = SeatId::new();
    let (_, _, run) = super::super::create_run(&store, project, owner);
    store.begin_run(&run).unwrap();
    let source = append_answer_call(&store, run.id, call, &input);
    enable_away(&store);
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE seats SET project_id=?1 WHERE id=?2",
            rusqlite::params![other_project.to_string(), owner.to_string()],
        )
        .unwrap();
    assert!(matches!(
        store.answer_decision_from_host_run(input, source, owner),
        Err(hull_store::StoreError::Team(
            hull_store::TeamErrorKind::SeatNotFound
        ))
    ));
    let state: String = connection
        .query_row(
            "SELECT state FROM decisions WHERE decision_id=?1",
            [decision.id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "open");
    assert!(
        store
            .pending_host_wakes_due_page(hull_core::Timestamp::now(), None, 10)
            .unwrap()
            .wakes
            .is_empty()
    );
}

#[test]
fn project_seat_answers_seat_held_host_question_once_while_away() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = super::super::create_project(&store, directory.path());
    let owner = SeatId::new();
    let (_, _, run) = super::super::create_run(&store, project, owner);
    store.begin_run(&run).unwrap();
    assert_eq!(store.project_lead_designation(project).unwrap().seat, None);
    let decision = HostDecision {
        run: RunId::new(),
        id: hull_core::DecisionId::new(),
        option: hull_core::DecisionOptionId::new(),
        owner: SeatId::HULL_LEAD,
    };
    let mut request = host_decision_request(decision.id, decision.owner, decision.option);
    request.route[0].holder = Actor::Seat(owner);
    store
        .create_decision(hull_store::CreateDecisionInput {
            actor: Actor::Seat(decision.owner),
            owner: decision.owner,
            request,
        })
        .unwrap();
    let call = ToolCallId::new();
    let mut input = automatic_answer(&decision, call);
    input.continuation_wake = None;
    let source = append_answer_call(&store, run.id, call, &input);
    enable_away(&store);
    assert!(
        store
            .answer_decision_from_host_run(input.clone(), source, SeatId::new())
            .is_err()
    );
    store
        .answer_decision_from_host_run(input.clone(), source, owner)
        .unwrap();
    store
        .answer_decision_from_host_run(input, source, owner)
        .unwrap();
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite3")).unwrap();
    let state: String = connection
        .query_row(
            "SELECT state FROM decisions WHERE decision_id=?1",
            [decision.id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "answered");
    assert!(
        store
            .pending_host_wakes_due_page(hull_core::Timestamp::now(), None, 10)
            .unwrap()
            .wakes
            .is_empty()
    );
}

#[test]
fn automatic_host_answer_requires_away_and_live_other_host_run_with_recorded_call() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let decision = create_host_tool_decision(&store);
    let call = ToolCallId::new();
    let input = automatic_answer(&decision, call);
    let source = append_answer_call(&store, decision.run, call, &input);
    assert!(
        store.answer_decision(input.clone()).is_err(),
        "unbound system answer must fail"
    );
    assert!(
        store
            .answer_decision_from_host_run(input.clone(), source, decision.owner)
            .is_err(),
        "source cannot answer its own question"
    );
    let source = begin_triage(&store, &decision, call, &input);
    assert!(
        store
            .answer_decision_from_host_run(input.clone(), source, decision.owner)
            .is_err(),
        "Away off must fail"
    );
    enable_away(&store);
    reject_forged_authority(&store, &decision, source, &input);
    reject_project_authority(&store, &directory, &input, source);
    store
        .answer_decision_from_host_run(input.clone(), source, decision.owner)
        .unwrap();
    store
        .answer_decision_from_host_run(input, source, decision.owner)
        .unwrap();
    let wakes = store
        .pending_host_wakes_due_page(hull_core::Timestamp::now(), None, 10)
        .unwrap();
    assert_eq!(wakes.wakes.len(), 1);
}
