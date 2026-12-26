use super::*;
use crate::{append_call, go_away, later_attempt, seat, sql, start_work};
use hull_core::{
    AnswerOrigin, CommandId, DecisionResponsePayload, DecisionSource, DecisionValue, Scope,
    ToolCall, ToolCallId,
};
use hull_store::{AnswerDecisionInput, CreateDecisionInput};

fn automatic_answer(decision: &HostDecision, call: ToolCallId) -> AnswerDecisionInput {
    let mut input = manual_answer(decision.id, decision.option, Some(WakeId::new()));
    input.answer.command = CommandId::from_uuid(call.as_uuid());
    input.answer.actor = Actor::System;
    input.answer.origin = AnswerOrigin::Automatic {
        delegating_authority: Actor::User,
    };
    input.answer.note = Some("User preference".into());
    input
}

/// Records the `answer_decision` call that carries `input`, naming `project` as its target.
fn append_answer_call(
    store: &Store,
    run: RunId,
    call: ToolCallId,
    project: Option<ProjectId>,
    input: &AnswerDecisionInput,
) -> DecisionSource {
    let arguments = serde_json::json!({
        "project_id": project, "decision_id": input.answer.decision,
        "option_id": input.answer.selected_option, "answer": "Use the proposed option",
        "basis": input.answer.note
    });
    let call = ToolCall::new(call, "answer_decision", arguments).unwrap();
    append_call(store, run, call)
}

/// A project seat with a live run.
fn project_seat_run(store: &Store, directory: &TempDir) -> (ProjectId, SeatId, RunId) {
    let project = create_project(store, directory.path());
    let owner = seat(store, project, "Worker");
    let (_, run) = start_work(store, project, owner);
    (project, owner, run)
}

fn create_unrun_decision(
    store: &Store,
    scope: DecisionScope,
    owner: SeatId,
) -> (DecisionId, DecisionOptionId) {
    let request = decision_request(scope, owner, None);
    let ids = (request.id, request.response_options[0].id);
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(owner),
            owner,
            request,
        })
        .unwrap();
    ids
}

fn begin_triage(
    store: &Store,
    decision: &HostDecision,
    call: ToolCallId,
    input: &AnswerDecisionInput,
) -> DecisionSource {
    finish(store, decision, RunState::Completed);
    let triage = RunId::new();
    crate::begin_run(store, triage, RunTarget::Host, decision.owner);
    append_answer_call(store, triage, call, None, input)
}

fn decision_state(directory: &TempDir, decision: DecisionId) -> String {
    sql(directory)
        .query_row(
            "SELECT state FROM decisions WHERE decision_id=?1",
            [decision.to_string()],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn host_answer_call_cannot_be_retargeted_to_another_valid_decision_or_option() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let first = create_host_tool_decision(&store);
    let mut request = decision_request(DecisionScope::Host, first.owner, None);
    let second = HostDecision {
        id: request.id,
        option: request.response_options[0].id,
        ..first
    };
    let mut other = request.response_options[0].clone();
    other.id = DecisionOptionId::new();
    let alternative = other.id;
    request.response_options.push(other);
    store
        .create_decision_for_run(hull_store::CreateDecisionForRunInput {
            source: ask_user(&store, first.run, second.id),
            actor: Actor::Seat(first.owner),
            owner: first.owner,
            request,
            about_seat: None,
        })
        .unwrap();
    let call = ToolCallId::new();
    let input = automatic_answer(&second, call);
    let source = begin_triage(&store, &second, call, &input);
    go_away(&store);
    for (decision, option) in [(first.id, first.option), (second.id, alternative)] {
        let mut changed = input.clone();
        changed.answer.decision = decision;
        changed.answer.selected_option = option;
        assert!(
            store
                .answer_decision_from_host_run(changed, source, second.owner)
                .is_err()
        );
    }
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
    go_away(&store);
    let mut changed = input.clone();
    changed.answer.note = Some("Other basis".into());
    let current = append_answer_call(&store, earlier.run(), call, None, &changed);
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
    let (project, owner, run) = project_seat_run(&store, &directory);
    let other = create_project(&store, directory.path());
    let scope = DecisionScope::Project(Scope::of_project(project));
    let (id, option) = create_unrun_decision(&store, scope, owner);
    go_away(&store);
    let call = ToolCallId::new();
    let decision = HostDecision {
        run,
        id,
        option,
        owner,
    };
    let mut input = automatic_answer(&decision, call);
    input.continuation_wake = None;
    let wrong = append_answer_call(&store, run, call, Some(other), &input);
    assert!(matches!(
        store.answer_project_decision_from_run(input.clone(), wrong, owner),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotAuthorized
        ))
    ));
    let correct = append_answer_call(&store, run, call, Some(project), &input);
    store
        .answer_project_decision_from_run(input, correct, owner)
        .unwrap();
}

#[test]
fn project_seat_answers_host_question_once_while_away() {
    // Asked by a Hull run that waits for a continuation, or held by the seat with no run.
    for from_run in [true, false] {
        let directory = TempDir::new().unwrap();
        let store = open_store(&directory);
        let decision = if from_run {
            create_host_tool_decision(&store)
        } else {
            let (id, option) =
                create_unrun_decision(&store, DecisionScope::Host, SeatId::HULL_LEAD);
            HostDecision {
                run: RunId::new(),
                id,
                option,
                owner: SeatId::HULL_LEAD,
            }
        };
        let (project, owner, run) = project_seat_run(&store, &directory);
        assert_eq!(store.project_lead_designation(project).unwrap().seat, None);
        let call = ToolCallId::new();
        let mut input = automatic_answer(&decision, call);
        if !from_run {
            input.continuation_wake = None;
        }
        let source = append_answer_call(&store, run, call, None, &input);
        let mut changed = input.clone();
        changed.answer.note = Some("Different basis".into());
        let answer = |input: &AnswerDecisionInput, source, seat| {
            store.answer_decision_from_host_run(input.clone(), source, seat)
        };
        assert!(answer(&input, source, owner).is_err(), "Away off must fail");
        go_away(&store);
        assert!(answer(&input, source, SeatId::new()).is_err());
        assert!(answer(&input, later_attempt(source), owner).is_err());
        assert!(answer(&changed, source, owner).is_err());
        answer(&input, source, owner).unwrap();
        answer(&input, source, owner).unwrap();
        assert_eq!(decision_state(&directory, decision.id), "answered");
        assert_eq!(host_wakes(&store).len(), usize::from(from_run));
    }
}

#[test]
fn project_seat_that_left_its_project_cannot_answer_host_question() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let decision = create_host_tool_decision(&store);
    let call = ToolCallId::new();
    let input = automatic_answer(&decision, call);
    let (_, owner, run) = project_seat_run(&store, &directory);
    let other_project = create_project(&store, directory.path());
    let source = append_answer_call(&store, run, call, None, &input);
    go_away(&store);
    sql(&directory)
        .execute(
            "UPDATE seats SET project_id=?1 WHERE id=?2",
            rusqlite::params![other_project.to_string(), owner.to_string()],
        )
        .unwrap();
    assert!(matches!(
        store.answer_decision_from_host_run(input, source, owner),
        Err(StoreError::Team(hull_store::TeamErrorKind::SeatNotFound))
    ));
    assert_eq!(decision_state(&directory, decision.id), "open");
    assert!(host_wakes(&store).is_empty());
}

#[test]
fn automatic_host_answer_requires_away_and_live_other_host_run_with_recorded_call() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let decision = create_host_tool_decision(&store);
    let owner = decision.owner;
    let call = ToolCallId::new();
    let input = automatic_answer(&decision, call);
    let answer = |input: &AnswerDecisionInput, source, seat| {
        store.answer_decision_from_host_run(input.clone(), source, seat)
    };
    let own = append_answer_call(&store, decision.run, call, None, &input);
    assert!(
        store.answer_decision(input.clone()).is_err(),
        "unbound system answer must fail"
    );
    assert!(
        answer(&input, own, owner).is_err(),
        "source cannot answer its own question"
    );
    let source = begin_triage(&store, &decision, call, &input);
    assert!(answer(&input, source, owner).is_err(), "Away off must fail");
    go_away(&store);

    assert!(answer(&input, source, SeatId::new()).is_err());
    assert!(answer(&input, later_attempt(source), owner).is_err());
    let mut note = input.clone();
    note.answer.note = Some("Different basis".into());
    let mut payload = input.clone();
    payload.answer.payload = DecisionResponsePayload::Choose {
        value: DecisionValue::Text("Different answer".into()),
    };
    let mut manual = input.clone();
    manual.answer.origin = AnswerOrigin::Manual;
    manual.answer.actor = Actor::User;
    // A project question cannot borrow the Hull-wide authority.
    let (project, project_owner, _) = project_seat_run(&store, &directory);
    let scope = DecisionScope::Project(Scope::of_project(project));
    let mut retargeted = input.clone();
    (
        retargeted.answer.decision,
        retargeted.answer.selected_option,
    ) = create_unrun_decision(&store, scope, project_owner);
    retargeted.continuation_wake = None;
    for forged in [
        automatic_answer(&decision, ToolCallId::new()),
        note,
        payload,
        manual,
        retargeted,
    ] {
        assert!(answer(&forged, source, owner).is_err());
    }

    answer(&input, source, owner).unwrap();
    answer(&input, source, owner).unwrap();
    assert_eq!(host_wakes(&store).len(), 1);
}
