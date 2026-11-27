use super::*;

fn run_decision_source(
    store: &Store,
    run: RunId,
    attempt: AttemptId,
    decision: DecisionId,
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
    store.append_transcript(run, attempt, &message).unwrap();
    hull_core::DecisionSource::ToolCall {
        run,
        attempt,
        assistant_message,
        call,
    }
}

fn question_without_result() -> (
    TempDir,
    Store,
    ProjectId,
    SeatId,
    RunId,
    DecisionId,
    hull_core::DecisionSource,
) {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (run, attempt, task) = start_attempt_with_source(&store, project, owner);
    let request = run_decision_request(project, owner, task);
    let decision = request.id;
    let source = run_decision_source(&store, run, attempt, decision);
    store
        .create_decision_for_run(CreateDecisionForRunInput {
            source,
            actor: Actor::Seat(owner),
            owner,
            request,
        })
        .unwrap();
    (directory, store, project, owner, run, decision, source)
}

fn append_question_result(store: &Store, run: RunId, decision: DecisionId) {
    let call = hull_core::ToolCallId::from_uuid(decision.as_uuid());
    let result = hull_core::ContentBlock::ToolResult(hull_core::ToolResult::new(
        call,
        hull_core::ToolOutcome::Success { content: vec![] },
    ));
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            &hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::Tool,
                vec![result],
            ),
        )
        .unwrap();
}

fn question_with_saved_result() -> (
    TempDir,
    Store,
    ProjectId,
    SeatId,
    RunId,
    DecisionId,
    hull_core::DecisionSource,
) {
    let fixture = question_without_result();
    append_question_result(&fixture.1, fixture.4, fixture.5);
    fixture
}

#[test]
fn interrupted_source_after_result_does_not_become_ready_on_reopen() {
    let (directory, store, project, _, run, decision, source) = question_with_saved_result();
    store
        .set_presence(hull_core::SetPresenceInput {
            actor: Actor::User,
            expected_revision: hull_core::AwayPolicyRevision::FIRST,
            mode: hull_core::PresenceMode::Away,
            interval: Some(hull_core::AwayIntervalId::new()),
        })
        .unwrap();
    drop(store);
    let reopened = open_store(&directory);
    let record = reopened
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap();
    assert_eq!(record.snapshot.away_triage, None);
    assert!(reopened.next_away_triage().unwrap().is_none());
    assert!(
        reopened
            .complete_away_triage_hook(Some(project), decision, source)
            .is_err()
    );
    assert_eq!(
        reopened
            .run_record(Some(project), run)
            .unwrap()
            .unwrap()
            .state,
        hull_core::RunState::Interrupted
    );
    assert!(reopened.pending_messages(None).unwrap().is_empty());
}

#[test]
fn manual_answer_wins_over_late_hook_completion() {
    let (_directory, store, project, _owner, _run, decision, source) = question_with_saved_result();
    let snapshot = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap()
        .snapshot;
    let option = &snapshot.request.response_options[0];
    store
        .answer_decision(hull_store::AnswerDecisionInput {
            answer: hull_core::DecisionAnswer {
                decision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option.id,
                payload: hull_core::DecisionResponsePayload::Choose {
                    value: hull_core::DecisionValue::Text("Use the proposed option".into()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: Some(hull_core::WakeId::new()),
        })
        .unwrap();
    assert!(
        !store
            .complete_away_triage_hook(Some(project), decision, source)
            .unwrap()
    );
    assert!(store.pending_messages(None).unwrap().is_empty());
}

#[test]
fn explicit_retry_wins_over_late_hook_completion() {
    let (_directory, store, project, _owner, _run, decision, source) = question_with_saved_result();
    let hull = store.hull_seat_id();
    let message = hull_store::PendingMessage {
        id: hull_core::MessageId::new(),
        seat: hull,
        work: None,
        from_seat: hull,
        text: "Review again".into(),
        display_text: None,
        created_at: Timestamp::now(),
    };
    let id = message.id;
    let retry = hull_core::AwayTriageRetry {
        command: CommandId::new(),
        expected_revision: hull_core::DecisionRevision::FIRST,
        expected: hull_core::AwayTriageExpectation::Unattributed,
    };
    store
        .claim_away_triage(hull_store::AwayTriageClaim {
            project: Some(project),
            decision,
            message,
            mode: hull_store::AwayTriageClaimMode::Retry {
                actor: Actor::User,
                retry,
            },
        })
        .unwrap()
        .unwrap();
    assert!(
        !store
            .complete_away_triage_hook(Some(project), decision, source)
            .unwrap()
    );
    assert_eq!(
        store
            .pending_messages(None)
            .unwrap()
            .iter()
            .map(|message| message.id)
            .collect::<Vec<_>>(),
        vec![id]
    );
}

#[test]
fn canceled_source_cannot_be_promoted_after_its_hook() {
    let (_directory, store, project, owner, run, decision, source) = question_with_saved_result();
    store
        .finish_run(run, hull_core::RunState::Cancelled, owner, None)
        .unwrap();
    assert!(
        store
            .complete_away_triage_hook(Some(project), decision, source)
            .is_err()
    );
    let record = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap();
    assert_eq!(record.snapshot.away_triage, None);
    assert!(store.pending_messages(None).unwrap().is_empty());
}

#[test]
fn away_claim_waits_for_the_exact_successful_question_and_hook_completion() {
    let (_directory, store, project, _owner, run, decision, source) = question_without_result();
    store
        .set_presence(hull_core::SetPresenceInput {
            actor: Actor::User,
            expected_revision: hull_core::AwayPolicyRevision::FIRST,
            mode: hull_core::PresenceMode::Away,
            interval: Some(hull_core::AwayIntervalId::new()),
        })
        .unwrap();
    let hull = store.hull_seat_id();
    let pending = hull_store::PendingMessage {
        id: hull_core::MessageId::new(),
        seat: hull,
        work: None,
        from_seat: hull,
        text: "Review the question".into(),
        display_text: None,
        created_at: Timestamp::now(),
    };
    let claim = || hull_store::AwayTriageClaim {
        project: Some(project),
        decision,
        message: pending.clone(),
        mode: hull_store::AwayTriageClaimMode::Automatic {
            expected_revision: hull_core::DecisionRevision::FIRST,
        },
    };
    assert_eq!(store.claim_away_triage(claim()).unwrap(), None);
    assert!(
        store
            .complete_away_triage_hook(Some(project), decision, source)
            .is_err()
    );
    append_question_result(&store, run, decision);
    assert_eq!(store.claim_away_triage(claim()).unwrap(), None);
    assert!(store.next_away_triage().unwrap().is_none());
    assert!(
        store
            .complete_away_triage_hook(Some(project), decision, source)
            .unwrap()
    );
    assert_eq!(store.claim_away_triage(claim()).unwrap(), Some(pending.id));
    assert_eq!(store.claim_away_triage(claim()).unwrap(), None);
    assert!(
        !store
            .complete_away_triage_hook(Some(project), decision, source)
            .unwrap()
    );
    assert_eq!(store.pending_messages(None).unwrap().len(), 1);
}

#[test]
fn unanswered_run_decision_blocks_new_run_admission_without_writing() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (run, attempt, task) = start_attempt_with_source(&store, project, owner);
    let request = run_decision_request(project, owner, task);
    let source = run_decision_source(&store, run, attempt, request.id);
    store
        .create_decision_for_run(CreateDecisionForRunInput {
            source,
            actor: Actor::Seat(owner),
            owner,
            request,
        })
        .unwrap();
    let new_run = hull_store::NewRun {
        id: RunId::new(),
        target: hull_core::RunTarget::Project { project, task },
        seat: owner,
        route_id: "route".into(),
        model: "model".into(),
    };
    let before = store.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        store.begin_run(&new_run),
        Err(StoreError::Work(hull_store::WorkErrorKind::Blocked))
    ));
    assert!(matches!(
        store.admit_generate(&new_run, hull_store::GenerateAdmissionOptions::default()),
        Err(StoreError::Work(hull_store::WorkErrorKind::Blocked))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert!(matches!(
        store.transcript_page(Some(project), new_run.id, None, 1, 1024),
        Err(StoreError::Run(hull_store::RunErrorKind::NotFound))
    ));
}

#[test]
fn duplicate_run_question_preserves_the_original_decision_and_blocker() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (run, attempt, task) = start_attempt_with_source(&store, project, owner);
    let request = run_decision_request(project, owner, task);
    let decision = request.id;
    let source = run_decision_source(&store, run, attempt, decision);
    let input = CreateDecisionForRunInput {
        source,
        actor: Actor::Seat(owner),
        owner,
        request,
    };
    let connection = super::reject_decision_activity(&directory);
    let unblocked = store.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        store.create_decision_for_run(input.clone()),
        Err(StoreError::Persistence(
            hull_store::PersistenceError::Sqlite(_)
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), unblocked);
    assert!(matches!(
        store.get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision
        ),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotFound
        ))
    ));
    connection
        .execute_batch("DROP TRIGGER reject_decision_activity")
        .unwrap();
    store.create_decision_for_run(input.clone()).unwrap();
    let before = store.work_snapshot(project, task, 10).unwrap();
    let history = store
        .decision_history_page(&[project], false, Some(project), decision, None, 20)
        .unwrap();
    assert!(matches!(
        store.create_decision_for_run(input),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::AlreadyExists
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert_eq!(
        store
            .decision_history_page(&[project], false, Some(project), decision, None, 20)
            .unwrap()
            .items,
        history.items
    );
}

#[test]
fn briefing_keeps_pre_interval_waiting_in_the_interval_snapshot() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (run, attempt, task) = start_attempt_with_source(&store, project, owner);
    let request = run_decision_request(project, owner, task);
    let decision = request.id;
    let option = request.response_options[0].id;
    let source = run_decision_source(&store, run, attempt, request.id);
    store
        .create_decision_for_run(CreateDecisionForRunInput {
            source,
            actor: Actor::Seat(owner),
            owner,
            request,
        })
        .unwrap();
    assert!(matches!(
        store.switch_route(
            run,
            "route",
            "model",
            &hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::Assistant,
                vec![]
            )
        ),
        Err(StoreError::Work(hull_store::WorkErrorKind::Blocked))
    ));
    let interval = hull_core::AwayIntervalId::new();
    store
        .set_presence(hull_core::SetPresenceInput {
            actor: Actor::User,
            expected_revision: hull_core::AwayPolicyRevision::FIRST,
            mode: hull_core::PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    let input = hull_core::AwayBriefingInput {
        interval,
        authorized_projects: vec![project],
        include_host: false,
    };
    let briefing = store.away_briefing(input.clone()).unwrap();
    let waiting = briefing
        .items
        .iter()
        .find(|item| item.kind == hull_core::BriefingKind::Waiting && item.decision.is_none())
        .unwrap();
    assert_eq!(waiting.task, Some(task));
    assert_eq!(waiting.id, format!("blocked/{interval}/{task}"));
    assert_eq!(waiting.summary.as_deref(), Some("Replay task"));
    assert!(
        waiting
            .reason
            .as_deref()
            .unwrap()
            .contains(&decision.to_string())
    );
    store
        .answer_decision(hull_store::AnswerDecisionInput {
            answer: hull_core::DecisionAnswer {
                decision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option,
                payload: hull_core::DecisionResponsePayload::Choose {
                    value: hull_core::DecisionValue::Text("Use the proposed option".into()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: Some(WakeId::new()),
        })
        .unwrap();
    let after_unblock = store.away_briefing(input).unwrap();
    assert!(
        after_unblock
            .items
            .iter()
            .all(|item| item.kind != hull_core::BriefingKind::Waiting)
    );
    assert_eq!(crate::pending_wakes(&store, project).unwrap().len(), 1);
}

fn cancelled_task_store(database: &std::path::Path) -> (Store, ProjectId, SeatId, TaskId) {
    let store = Store::open(database).unwrap();
    let project = create_project(&store);
    let owner = SeatId::new();
    super::super::ensure_test_seat(&store, project, owner).unwrap();
    let task = TaskId::new();
    store
        .create_task(project, task, "Cancelled ad-hoc task", owner)
        .unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(database).unwrap();
    assert_eq!(
        connection
            .execute(
                "UPDATE tasks SET state='cancelled' WHERE id=?1",
                [task.to_string()]
            )
            .unwrap(),
        1
    );
    drop(connection);
    (Store::open(database).unwrap(), project, owner, task)
}

#[test]
fn live_ask_user_can_be_created_when_cancelled_work_has_no_source_task() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("ad-hoc-ask-user.sqlite3");
    let (store, project, owner, task) = cancelled_task_store(&database);
    let run = hull_store::NewRun {
        id: RunId::new(),
        target: hull_core::RunTarget::Project { project, task },
        seat: owner,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    };
    store.begin_run(&run).unwrap();
    let mut request = run_decision_request(project, owner, task);
    request.origin.task = None;
    let source = run_decision_source(&store, run.id, AttemptId::FIRST, request.id);
    store
        .create_decision_for_run(CreateDecisionForRunInput {
            source,
            actor: Actor::Seat(owner),
            owner,
            request: request.clone(),
        })
        .unwrap();

    assert_eq!(
        store
            .run_record(Some(project), run.id)
            .unwrap()
            .unwrap()
            .source_task_id,
        None
    );
    assert_eq!(
        store
            .get_decision(
                hull_store::DecisionReadScope::new(&[project], false, Some(project),),
                request.id,
            )
            .unwrap()
            .snapshot
            .request
            .origin
            .task,
        None
    );
}

#[test]
fn forged_tool_call_provenance_is_rejected_without_writing() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (run, attempt, task) = start_attempt_with_source(&store, project, owner);
    let request = run_decision_request(project, owner, task);
    let valid_source = run_decision_source(&store, run, attempt, request.id);
    let forged_source = match valid_source {
        hull_core::DecisionSource::ToolCall {
            run,
            attempt,
            assistant_message,
            ..
        } => hull_core::DecisionSource::ToolCall {
            run,
            attempt,
            assistant_message,
            call: hull_core::ToolCallId::new(),
        },
        hull_core::DecisionSource::Run { .. } => unreachable!(),
    };
    assert!(matches!(
        store.create_decision_for_run(CreateDecisionForRunInput {
            source: forged_source,
            actor: Actor::Seat(owner),
            owner,
            request: request.clone(),
        }),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::InvalidState
        ))
    ));
    assert!(matches!(
        store.get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project),),
            request.id,
        ),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotFound
        ))
    ));
}

#[test]
fn stale_tool_call_provenance_is_rejected_without_writing() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (run, attempt, task) = start_attempt_with_source(&store, project, owner);
    let request = run_decision_request(project, owner, task);
    let valid_source = run_decision_source(&store, run, attempt, request.id);
    let stale_source = match valid_source {
        hull_core::DecisionSource::ToolCall {
            run,
            assistant_message,
            call,
            ..
        } => hull_core::DecisionSource::ToolCall {
            run,
            attempt: AttemptId::from_number(2).unwrap(),
            assistant_message,
            call,
        },
        hull_core::DecisionSource::Run { .. } => unreachable!(),
    };
    assert!(matches!(
        store.create_decision_for_run(CreateDecisionForRunInput {
            source: stale_source,
            actor: Actor::Seat(owner),
            owner,
            request: request.clone(),
        }),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::InvalidState
        ))
    ));
    assert!(matches!(
        store.get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project),),
            request.id,
        ),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotFound
        ))
    ));
}

#[test]
fn run_bound_decision_rejects_an_unrelated_same_scope_work_origin() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (run, attempt, _) = start_attempt_with_source(&store, project, owner);
    let foreign_task = TaskId::new();
    store
        .create_work(CreateWorkInput {
            task: foreign_task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Unrelated same-scope task".into(),
            outcome: "Complete unrelated work".into(),
            done_condition: "The unrelated task is complete".into(),
            owner,
        })
        .unwrap();
    let request = run_decision_request(project, owner, foreign_task);
    let source = run_decision_source(&store, run, attempt, request.id);
    let input = CreateDecisionForRunInput {
        source,
        actor: Actor::Seat(owner),
        owner,
        request,
    };

    assert!(matches!(
        store.create_decision_for_run(input),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::InvalidState
        ))
    ));
}
