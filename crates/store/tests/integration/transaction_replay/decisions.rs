use super::*;

#[test]
fn unanswered_run_decision_blocks_new_run_admission_without_writing() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (run, attempt, task) = start_attempt_with_source(&store, project, owner);
    store
        .create_decision_for_run(CreateDecisionForRunInput {
            command_id: CommandId::new(),
            run,
            attempt,
            actor: Actor::Seat(owner),
            owner,
            request: run_decision_request(project, owner, task),
        })
        .unwrap();
    let new_run = hull_store::NewRun {
        id: RunId::new(),
        target: hull_core::RunTarget::Project { project, task },
        seat: owner,
        route_id: "route".into(),
        model: "model".into(),
    };
    let before = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    assert!(matches!(
        store.begin_run(&new_run),
        Err(StoreError::WorkBlocked)
    ));
    assert!(matches!(
        store.admit_generate(
            CommandId::new(),
            &new_run,
            hull_store::GenerateAdmissionOptions::default()
        ),
        Err(StoreError::WorkBlocked)
    ));
    assert_eq!(
        store.events_after(project, EventCursor::ZERO, 100).unwrap(),
        before
    );
    assert!(matches!(
        store.transcript_page(Some(project), new_run.id, None, 1, 1024),
        Err(StoreError::RunNotFound)
    ));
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
    store
        .create_decision_for_run(CreateDecisionForRunInput {
            command_id: CommandId::new(),
            run,
            attempt,
            actor: Actor::Seat(owner),
            owner,
            request,
        })
        .unwrap();
    let blocked = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    let source = blocked
        .events
        .iter()
        .find(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::TaskBlocked { task: blocked_task, .. } if blocked_task == task
            )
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
        Err(StoreError::WorkBlocked)
    ));
    let interval = hull_core::AwayIntervalId::new();
    store
        .set_presence(hull_core::SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: hull_core::AwayPolicyRevision::FIRST,
            mode: hull_core::PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    let input = hull_core::AwayBriefingInput {
        interval,
        actor: Actor::User,
        authorized_projects: vec![project],
    };
    let briefing = store.away_briefing(input.clone()).unwrap();
    let waiting = briefing
        .items
        .iter()
        .find(|item| item.kind == hull_core::BriefingKind::Waiting && item.decision.is_none())
        .unwrap();
    assert_eq!(waiting.task, Some(task));
    assert_eq!(waiting.id, format!("blocked/{interval}/{task}"));
    assert!(waiting.occurred_at >= source.occurred_at);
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
                expected_revision: DecisionRevision::FIRST,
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
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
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
            command_id: CommandId::new(),
            task: foreign_task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Unrelated same-scope task".into(),
            outcome: "Complete unrelated work".into(),
            done_condition: "The unrelated task is complete".into(),
            owner,
            source_revision: None,
        })
        .unwrap();
    let input = CreateDecisionForRunInput {
        command_id: CommandId::new(),
        run,
        attempt,
        actor: Actor::Seat(owner),
        owner,
        request: run_decision_request(project, owner, foreign_task),
    };

    assert!(matches!(
        store.create_decision_for_run(input),
        Err(StoreError::InvalidDecisionState)
    ));
}
