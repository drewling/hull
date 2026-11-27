use super::*;

mod away_authority;

struct HostDecision {
    run: RunId,
    id: hull_core::DecisionId,
    option: hull_core::DecisionOptionId,
    owner: SeatId,
}

fn host_decision_request(
    id: hull_core::DecisionId,
    owner: SeatId,
    option: hull_core::DecisionOptionId,
) -> hull_core::DecisionRequest {
    let now = hull_core::Timestamp::now();
    hull_core::DecisionRequest {
        id,
        revision: hull_core::DecisionRevision::FIRST,
        scope: hull_core::DecisionScope::Host,
        created_at: now,
        origin: hull_core::DecisionOrigin {
            task: None,
            requester: owner,
        },
        route: vec![hull_core::DecisionRouteHop {
            holder: hull_core::Actor::User,
            entered_at: now,
            state: hull_core::DecisionHopState::Current,
        }],
        current_hop: Some(0),
        state: hull_core::DecisionState::Open,
        urgency: hull_core::DecisionUrgency::Normal,
        blocked: hull_core::BlockedWorkContext {
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: hull_core::DecisionQuestionKind::Choose,
        question: "Which Hull-wide option should we use?".to_owned(),
        response_options: vec![hull_core::DecisionOption {
            id: option,
            response: hull_core::DecisionResponseKind::Choose,
            label: "Use the proposed option".to_owned(),
            constraints: Vec::new(),
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}

fn host_tool_call_source(
    store: &Store,
    run: RunId,
    decision: hull_core::DecisionId,
) -> hull_core::DecisionSource {
    let assistant_message = hull_core::MessageId::new();
    let call = hull_core::ToolCallId::from_uuid(decision.as_uuid());
    let message = hull_core::Message::new(
        assistant_message,
        hull_core::Role::Assistant,
        vec![hull_core::ContentBlock::ToolCall(
            hull_core::ToolCall::new(call, "project.ask_user", serde_json::json!({})).unwrap(),
        )],
    );
    store
        .append_transcript(run, hull_core::AttemptId::FIRST, &message)
        .unwrap();
    hull_core::DecisionSource::ToolCall {
        run,
        attempt: hull_core::AttemptId::FIRST,
        assistant_message,
        call,
    }
}

fn create_host_tool_decision(store: &Store) -> HostDecision {
    let owner = SeatId::HULL_LEAD;
    let run = NewRun {
        id: RunId::new(),
        target: RunTarget::Host,
        seat: owner,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    };
    store.begin_run(&run).unwrap();
    let id = hull_core::DecisionId::new();
    let option = hull_core::DecisionOptionId::new();
    let request = host_decision_request(id, owner, option);
    let source = host_tool_call_source(store, run.id, id);
    store
        .create_decision_for_run(hull_store::CreateDecisionForRunInput {
            source,
            actor: hull_core::Actor::Seat(owner),
            owner,
            request,
        })
        .unwrap();
    HostDecision {
        run: run.id,
        id,
        option,
        owner,
    }
}

fn answer_host_tool_decision(
    store: &Store,
    decision: &HostDecision,
    wake: hull_core::WakeId,
) -> hull_store::AnswerDecisionInput {
    let input = hull_store::AnswerDecisionInput {
        answer: hull_core::DecisionAnswer {
            decision: decision.id,
            command: CommandId::new(),
            actor: hull_core::Actor::User,
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: decision.option,
            payload: hull_core::DecisionResponsePayload::Choose {
                value: hull_core::DecisionValue::Text("Use the proposed option".to_owned()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: Some(wake),
    };
    store.answer_decision(input.clone()).unwrap();
    input
}

#[test]
fn project_free_run_requires_an_existing_project_free_owner() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let host_run = |seat| NewRun {
        id: RunId::new(),
        target: RunTarget::Host,
        seat,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    };
    assert!(matches!(
        store.begin_run(&host_run(SeatId::new())),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));

    let run = host_run(SeatId::HULL_LEAD);
    let id = run.id;
    store.begin_run(&run).unwrap();
    store
        .finish_run(id, hull_core::RunState::Completed, SeatId::HULL_LEAD, None)
        .unwrap();
}

#[test]
fn host_decisions_are_readable_with_no_project_authorization() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let decision = create_host_tool_decision(&store);
    let inbox = store
        .decision_inbox_page(
            hull_core::Actor::User,
            &[],
            true,
            hull_core::DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    assert_eq!(inbox.decisions[0].request.id, decision.id);
    let record = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[], true, None),
            decision.id,
        )
        .unwrap();
    assert_eq!(
        record.snapshot.request.scope,
        hull_core::DecisionScope::Host
    );
    let history = store
        .decision_history_page(&[], true, None, decision.id, None, 10)
        .unwrap();
    assert_eq!(history.items.len(), 1);
    assert_eq!(
        history.items[0].kind,
        hull_core::DecisionActivityKind::Opened
    );
}

#[test]
fn host_inbox_cursor_requires_host_authorization() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let first = create_host_tool_decision(&store);
    store
        .finish_run(first.run, hull_core::RunState::Completed, first.owner, None)
        .unwrap();
    let second = create_host_tool_decision(&store);
    let page = store
        .decision_inbox_page(
            hull_core::Actor::User,
            &[],
            true,
            hull_core::DecisionInboxFilter::WaitingOnYou,
            None,
            1,
        )
        .unwrap();
    let cursor = page.next_after_id.unwrap();
    let remaining = store
        .decision_inbox_page(
            hull_core::Actor::User,
            &[],
            true,
            hull_core::DecisionInboxFilter::WaitingOnYou,
            Some(cursor),
            1,
        )
        .unwrap();
    let mut ids = vec![
        page.decisions[0].request.id,
        remaining.decisions[0].request.id,
    ];
    ids.sort_unstable();
    let mut expected = vec![first.id, second.id];
    expected.sort_unstable();
    assert_eq!(ids, expected);
    let project = create_project(&store, directory.path());
    assert!(matches!(
        store.decision_inbox_page(
            hull_core::Actor::User,
            &[project],
            false,
            hull_core::DecisionInboxFilter::WaitingOnYou,
            Some(cursor),
            1,
        ),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
}

#[test]
fn host_decision_scope_rejects_implicit_authority() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let decision = create_host_tool_decision(&store);
    assert!(matches!(
        store.get_decision(
            hull_store::DecisionReadScope::new(&[], false, None,),
            decision.id,
        ),
        Err(StoreError::Read(hull_store::ReadErrorKind::LimitExceeded))
    ));
}

#[test]
fn answered_host_wake_is_admitted_once_and_cannot_be_replayed_after_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("host-wake.sqlite3");
    let store = Store::open(&database).unwrap();
    let (decision, wake) = create_answered_host_wake(&store);
    store
        .finish_run(
            decision.run,
            hull_core::RunState::Completed,
            decision.owner,
            None,
        )
        .unwrap();
    let HostContinuation {
        resumed,
        admission,
        message,
    } = host_continuation(&store, &decision, wake);
    store
        .admit_generate(
            &resumed,
            hull_store::GenerateAdmissionOptions {
                wake: Some(&admission),
                initial_user_turn: Some(&message),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        store
            .pending_host_wakes_due_page(hull_core::Timestamp::now(), None, 10)
            .unwrap()
            .wakes
            .is_empty()
    );
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let replay = NewRun {
        id: RunId::new(),
        target: RunTarget::Host,
        seat: decision.owner,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    };
    assert!(matches!(
        reopened.admit_generate(
            &replay,
            hull_store::GenerateAdmissionOptions {
                wake: Some(&admission),
                initial_user_turn: Some(&message),
                ..Default::default()
            }
        ),
        Err(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible))
    ));
}

fn create_answered_host_wake(store: &Store) -> (HostDecision, hull_core::WakeId) {
    let decision = create_host_tool_decision(store);
    let wake = hull_core::WakeId::new();
    answer_host_tool_decision(store, &decision, wake);
    (decision, wake)
}

struct HostContinuation {
    resumed: NewRun,
    admission: hull_store::WakeGenerateAdmission,
    message: hull_core::Message,
}

fn host_continuation(
    store: &Store,
    decision: &HostDecision,
    wake: hull_core::WakeId,
) -> HostContinuation {
    let pending = store
        .pending_host_wakes_due_page(hull_core::Timestamp::now(), None, 10)
        .unwrap();
    assert_eq!(pending.wakes.len(), 1);
    let intent = pending.wakes.into_iter().next().unwrap();
    assert_eq!(intent.id, wake);
    let context = intent.continuation_context.unwrap();
    HostContinuation {
        resumed: NewRun {
            id: RunId::new(),
            target: RunTarget::Host,
            seat: decision.owner,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        },
        admission: hull_store::WakeGenerateAdmission {
            wake,
            target: hull_store::WakeAdmissionTarget::Host {
                source_run: decision.run,
                context: context.clone(),
            },
        },
        message: host_answer_message(&context),
    }
}

fn host_answer_message(context: &str) -> hull_core::Message {
    hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: format!(
                "The user answered your earlier question for this task. Use this structured response to continue the same work:\n{context}"
            ),
        }],
    )
}

fn assert_host_wake_rejected(
    store: &Store,
    resumed: &NewRun,
    admission: &hull_store::WakeGenerateAdmission,
    message: &hull_core::Message,
) {
    assert!(matches!(
        store.admit_generate(
            resumed,
            hull_store::GenerateAdmissionOptions {
                wake: Some(admission),
                initial_user_turn: Some(message),
                ..Default::default()
            },
        ),
        Err(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible))
    ));
}

#[test]
fn host_wake_rejects_forged_context_and_reused_user_messages() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let (decision, wake) = create_answered_host_wake(&store);
    store
        .finish_run(
            decision.run,
            hull_core::RunState::Completed,
            decision.owner,
            None,
        )
        .unwrap();
    let HostContinuation {
        resumed,
        admission,
        message,
    } = host_continuation(&store, &decision, wake);

    let forged = hull_store::WakeGenerateAdmission {
        wake,
        target: hull_store::WakeAdmissionTarget::Host {
            source_run: decision.run,
            context: "forged answer".into(),
        },
    };
    assert_host_wake_rejected(
        &store,
        &resumed,
        &forged,
        &host_answer_message("forged answer"),
    );
    let forged_message = hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: "forged".into(),
        }],
    );
    assert_host_wake_rejected(&store, &resumed, &admission, &forged_message);
    let prior_id = store.transcripts_for_run(decision.run).unwrap()[0]
        .message
        .id();
    let reused_id =
        hull_core::Message::new(prior_id, hull_core::Role::User, message.content().to_vec());
    assert_host_wake_rejected(&store, &resumed, &admission, &reused_id);
    let forged_summary = message.with_covered_up_to(hull_core::MessageId::new());
    assert_host_wake_rejected(&store, &resumed, &admission, &forged_summary);
}

fn pending_host_wake(store: &Store) -> hull_store::WakeIntent {
    let wakes = store
        .pending_host_wakes_due_page(hull_core::Timestamp::now(), None, 10)
        .unwrap()
        .wakes;
    assert_eq!(wakes.len(), 1);
    wakes[0].clone()
}

#[test]
fn host_admission_rejects_noncompleted_sources_without_consuming_wake() {
    for state in [
        hull_core::RunState::Running,
        hull_core::RunState::Interrupted,
        hull_core::RunState::Failed,
        hull_core::RunState::Cancelled,
    ] {
        let directory = TempDir::new().unwrap();
        let store = open_store(&directory);
        let (decision, wake) = create_answered_host_wake(&store);
        if state != hull_core::RunState::Running {
            store
                .finish_run(decision.run, state, decision.owner, None)
                .unwrap();
        }
        let before = pending_host_wake(&store);
        let continuation = host_continuation(&store, &decision, wake);
        assert_host_wake_rejected(
            &store,
            &continuation.resumed,
            &continuation.admission,
            &continuation.message,
        );
        assert_eq!(pending_host_wake(&store), before);
        assert!(
            store
                .run_record(None, continuation.resumed.id)
                .unwrap()
                .is_none()
        );
    }
}

fn interrupted_host_fixture() -> (TempDir, Store, HostDecision, hull_store::WakeIntent) {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("host-stop.sqlite3")).unwrap();
    let (decision, _) = create_answered_host_wake(&store);
    store
        .finish_run(
            decision.run,
            hull_core::RunState::Interrupted,
            decision.owner,
            None,
        )
        .unwrap();
    let wake = pending_host_wake(&store);
    (directory, store, decision, wake)
}

#[test]
fn host_interrupted_stop_rejects_forged_fields() {
    let (_directory, store, decision, wake) = interrupted_host_fixture();
    let mut forged_source = wake.clone();
    forged_source.target = hull_core::WakeTarget::Host {
        source_run: RunId::new(),
        seat: decision.owner,
    };
    let mut forged_seat = wake.clone();
    forged_seat.target = hull_core::WakeTarget::Host {
        source_run: decision.run,
        seat: SeatId::new(),
    };
    let mut forged_project = wake.clone();
    forged_project.target = hull_core::WakeTarget::ProjectChat {
        project: hull_core::ProjectId::new(),
        source_run: decision.run,
        seat: decision.owner,
    };
    let mut forged_decision = wake.clone();
    forged_decision.decision = Some(hull_core::DecisionId::new());
    let mut forged_revision = wake.clone();
    forged_revision.revision += 1;
    for forged in [
        forged_source,
        forged_seat,
        forged_project,
        forged_decision,
        forged_revision,
    ] {
        assert!(matches!(
            store.stop_interrupted_chat_wake(&forged),
            Err(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible))
        ));
        assert_eq!(pending_host_wake(&store), wake);
    }
}

#[test]
fn host_interrupted_stop_is_terminal_and_survives_reopen() {
    let (directory, store, decision, wake) = interrupted_host_fixture();
    let database = directory.path().join("host-stop.sqlite3");
    store.stop_interrupted_chat_wake(&wake).unwrap();
    assert!(matches!(
        store.stop_interrupted_chat_wake(&wake),
        Err(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible))
    ));
    assert!(
        store
            .pending_host_wakes_due_page(hull_core::Timestamp::now(), None, 10)
            .unwrap()
            .wakes
            .is_empty()
    );
    drop(store);
    let reopened = Store::open(&database).unwrap();
    let record = reopened
        .get_decision(
            hull_store::DecisionReadScope::new(&[], true, None),
            decision.id,
        )
        .unwrap();
    assert_eq!(
        record.continuation_stop,
        Some(hull_core::WakeStopReason::SourceInterrupted)
    );
}

#[test]
fn host_wake_defer_checks_scope_and_revision() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = super::create_project(&store, directory.path());
    let (decision, wake) = create_answered_host_wake(&store);
    let retry_at = hull_core::Timestamp::now();
    store
        .defer_wake(
            None,
            wake,
            decision.owner,
            0,
            retry_at,
            hull_store::WakeFailure::Transient,
        )
        .unwrap();
    assert!(matches!(
        store.defer_wake(
            None,
            wake,
            decision.owner,
            0,
            retry_at,
            hull_store::WakeFailure::Transient,
        ),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    assert!(matches!(
        store.defer_wake(
            Some(project),
            wake,
            decision.owner,
            1,
            retry_at,
            hull_store::WakeFailure::Transient,
        ),
        Err(StoreError::Project(hull_store::ProjectErrorKind::NotFound))
    ));
}

#[test]
fn stopped_host_wake_is_terminal_and_revision_fenced() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let (decision, wake) = create_answered_host_wake(&store);
    store
        .defer_wake(
            None,
            wake,
            decision.owner,
            0,
            hull_core::Timestamp::now(),
            hull_store::WakeFailure::Transient,
        )
        .unwrap();
    store
        .stop_wake(
            None,
            wake,
            decision.owner,
            1,
            hull_store::WakeStopReason::AttemptsExhausted,
        )
        .unwrap();
    assert!(matches!(
        store.stop_wake(
            None,
            wake,
            decision.owner,
            1,
            hull_store::WakeStopReason::AttemptsExhausted,
        ),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    assert!(matches!(
        store.defer_wake(
            None,
            wake,
            decision.owner,
            2,
            hull_core::Timestamp::now(),
            hull_store::WakeFailure::Transient,
        ),
        Err(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible))
    ));
}
