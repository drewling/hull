use super::*;
use hull_core::{
    Actor, AnswerOrigin, AwayIntervalId, CreateWorkInput, DecisionAnswer, DecisionResponsePayload,
    DecisionState, DecisionValue, PresenceMode, Scope, SetPresenceInput, TaskId, Timestamp, WakeId,
};
use hull_runtime::{
    AnswerDecisionInput, DecisionInboxFilter, DecisionReadContext, WakeDispatchInput,
    WakeDispatchOutcome,
};

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "The stop answer, absence of an automatic wake and explicit next turn form one user journey."
)]
async fn reviewed_turn_limit_stop_waits_for_a_new_user_turn_without_replaying_tools() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "create-once",
            "project.create_pod",
            serde_json::json!({"name":"One pod"}),
        ),
        text_turn("Paused at the turn limit"),
        text_turn("Continued with the user's guidance"),
    ]));
    let garden = garden_with_providers(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![])),
        provider.clone(),
    )
    .await;
    let task = TaskId::new();
    garden
        .runtime
        .create_task(garden.project, task, "Review work".into(), garden.lead)
        .await
        .unwrap();
    garden
        .runtime
        .set_seat_turn_limit(garden.lead, hull_core::SeatTurnLimit::Limited(1))
        .await
        .unwrap();
    let source_run = RunId::new();
    let message = |text: &str| {
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text { text: text.into() }],
        )
    };
    let execution = |run| SeatMessageExecution {
        run,
        work: Some((Scope::of_project(garden.project), task)),
        route: RouteId::from("lead-route"),
        max_output_tokens: None,
    };
    let result = garden
        .runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: garden.lead,
                message: message("Create one pod, then pause"),
                execution: execution(source_run),
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await;
    assert!(matches!(
        result,
        Err(hull_runtime::RuntimeError::ToolRoundLimit)
    ));
    assert_eq!(provider.request_count(), 2);
    let read = DecisionReadContext::for_local_user(vec![garden.project]).unwrap();
    let inbox = garden
        .runtime
        .decision_inbox_page(&read, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    let [question] = inbox.decisions.as_slice() else {
        panic!("one stop question expected")
    };
    assert!(
        matches!(question.source, Some(hull_core::DecisionSource::Run { run, .. }) if run == source_run)
    );
    let option = &question.request.response_options[0];
    garden
        .runtime
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: question.request.id,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: option.id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text(option.label.clone()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: None,
        })
        .await
        .unwrap();
    assert!(
        garden
            .runtime
            .pending_wakes_due(garden.project, Timestamp::now(), 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        garden
            .runtime
            .wake_history(garden.project, 10)
            .await
            .unwrap()
            .is_empty(),
        "acknowledging a stop must not create a future or terminal wake"
    );
    assert_eq!(
        provider.request_count(),
        2,
        "acknowledging a stop must not dispatch a run"
    );
    let next_run = RunId::new();
    assert_ne!(source_run, next_run);
    garden
        .runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: garden.lead,
                message: message("Continue with the remaining work"),
                execution: execution(next_run),
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    let next = garden
        .runtime
        .run_record(Some(garden.project), next_run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.state, hull_core::RunState::Completed);
    assert_eq!(provider.request_count(), 3);
    let roster = garden
        .runtime
        .project_roster(garden.project, 100)
        .await
        .unwrap();
    assert_eq!(
        roster
            .pods
            .iter()
            .filter(|pod| pod.name == "One pod")
            .count(),
        1
    );
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn completed_unpinned_task(garden: &Garden) -> TaskId {
    let task = TaskId::new();
    garden
        .runtime
        .create_work(CreateWorkInput {
            task,
            scope: Scope::of_project(garden.project),
            title: "Already completed".into(),
            outcome: "Complete the earlier work".into(),
            done_condition: "Work completed".into(),
            owner: garden.lead,
            source_revision: None,
        })
        .await
        .unwrap();
    let evidence = garden
        .runtime
        .write_work_execution_input_artifact(
            garden.project,
            task,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Earlier evidence".into(),
                }],
            )],
        )
        .await
        .unwrap();
    garden
        .runtime
        .complete_work_with_evidence(garden.project, task, garden.lead, vec![evidence])
        .await
        .unwrap();
    assert!(
        garden
            .runtime
            .task_execution_input(garden.project, task)
            .await
            .is_err()
    );
    task
}

async fn ask_from_project_chat(garden: &Garden, task: TaskId) -> hull_core::DecisionSnapshot {
    let source_run = RunId::new();
    garden
        .runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: garden.lead,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Please choose a direction".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: source_run,
                    work: Some((Scope::of_project(garden.project), task)),
                    route: RouteId::from("lead-route"),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    let record = garden
        .runtime
        .run_record(Some(garden.project), source_run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.source_task_id, None);
    let read = DecisionReadContext::for_local_user(vec![garden.project]).unwrap();
    let inbox = garden
        .runtime
        .decision_inbox_page(&read, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    let question = inbox.decisions[0].clone();
    assert_eq!(question.request.origin.task, None);
    question
}

async fn answer_project_chat(garden: &Garden, question: &hull_core::DecisionSnapshot) -> WakeId {
    let wake = WakeId::new();
    let option = &question.request.response_options[0];
    let answer = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision: question.request.id,
            command: CommandId::new(),
            actor: Actor::User,
            origin: AnswerOrigin::Manual,
            selected_option: option.id,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text(option.label.clone()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: Some(wake),
    };
    garden
        .runtime
        .answer_decision(answer.clone())
        .await
        .unwrap();
    garden.runtime.answer_decision(answer).await.unwrap();
    wake
}

async fn pending_dispatch(garden: &Garden, wake: WakeId) -> WakeDispatchInput {
    let wakes = garden
        .runtime
        .pending_wakes_due(garden.project, Timestamp::now(), 10)
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].id, wake);
    WakeDispatchInput {
        project: Some(garden.project),
        wake: wakes[0].clone(),
        route: Some(RouteId::from("lead-route")),
        effort: None,
        max_output_tokens: None,
    }
}

async fn assert_wake_consumed(garden: &Garden, input: WakeDispatchInput) {
    assert!(garden.runtime.dispatch_wake(input).await.is_err());
    assert!(
        garden
            .runtime
            .pending_wakes_due(garden.project, Timestamp::now(), 10)
            .await
            .unwrap()
            .is_empty()
    );
}

fn question_turn() -> hull_runtime::testing::Turn {
    tool_turn(
        "ask",
        "project.ask_user",
        serde_json::json!({
            "question": "Which direction?", "options": ["North", "South"]
        }),
    )
}

#[tokio::test]
async fn interrupted_host_chat_wake_is_stopped_and_reported_without_replay() {
    for state in ["interrupted", "failed", "cancelled"] {
        let fixture = host_question_fixture().await;
        let connection =
            rusqlite::Connection::open(fixture.root.path().join("store.sqlite")).unwrap();
        connection
            .execute(
                "UPDATE runs SET state=?1 WHERE id=?2",
                rusqlite::params![state, fixture.source_run.to_string()],
            )
            .unwrap();
        drop(connection);
        let (wake, input) = answer_host_question(&fixture).await;
        let mut changes = fixture.runtime.subscribe_changes();
        assert!(
            matches!(fixture.runtime.dispatch_wake(input.clone()).await.unwrap(),
            WakeDispatchOutcome::Stopped { wake: id, reason: hull_core::WakeStopReason::SourceInterrupted } if id == wake)
        );
        assert!(
            matches!(changes.recv().await.unwrap(), RuntimeChange::Data { project: None, decision: Some(id) } if id == fixture.snapshot.request.id)
        );
        assert!(fixture.runtime.dispatch_wake(input).await.is_err());
        assert!(
            fixture
                .runtime
                .pending_host_wakes_due_page(Timestamp::now(), None, 10)
                .await
                .unwrap()
                .wakes
                .is_empty()
        );
        let context = DecisionReadContext::for_local_user_including_host(Vec::new());
        let record = fixture
            .runtime
            .get_decision(&context, None, fixture.snapshot.request.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            record.continuation_stop,
            Some(hull_core::WakeStopReason::SourceInterrupted)
        );
        assert_eq!(fixture.provider.request_count(), 1);
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn interrupted_project_chat_wake_is_stopped_and_reported_without_replay() {
    for state in ["interrupted", "failed", "cancelled"] {
        let root = tempfile::tempdir().unwrap();
        let provider = Arc::new(ScriptedProvider::new(vec![question_turn()]));
        let garden = garden_with_providers(
            root.path(),
            Arc::new(ScriptedProvider::new(vec![])),
            provider.clone(),
        )
        .await;
        let task = completed_unpinned_task(&garden).await;
        let question = ask_from_project_chat(&garden, task).await;
        let source_run = question.source.unwrap().run();
        let connection = rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap();
        connection
            .execute(
                "UPDATE runs SET state=?1 WHERE id=?2",
                rusqlite::params![state, source_run.to_string()],
            )
            .unwrap();
        drop(connection);
        let wake = answer_project_chat(&garden, &question).await;
        let input = pending_dispatch(&garden, wake).await;
        let mut changes = garden.runtime.subscribe_changes();
        assert!(
            matches!(garden.runtime.dispatch_wake(input.clone()).await.unwrap(),
            WakeDispatchOutcome::Stopped { wake: id, reason: hull_core::WakeStopReason::SourceInterrupted } if id == wake)
        );
        let change = changes.recv().await.unwrap();
        assert!(
            matches!(change, hull_runtime::RuntimeChange::Data { project: Some(project), decision: Some(id) } if project == garden.project && id == question.request.id)
        );
        assert_wake_consumed(&garden, input).await;
        let project = garden.project;
        let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
        let record = garden
            .runtime
            .get_decision(&context, project, question.request.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            record.continuation_stop,
            Some(hull_core::WakeStopReason::SourceInterrupted)
        );
        assert_eq!(provider.request_count(), 1);
        garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        drop(garden);
        let reopened = Store::open(root.path().join("store.sqlite")).unwrap();
        let record = reopened
            .get_decision(
                hull_store::DecisionReadScope::new(&[project], false, Some(project)),
                question.request.id,
            )
            .unwrap();
        assert_eq!(
            record.continuation_stop,
            Some(hull_core::WakeStopReason::SourceInterrupted)
        );
    }
}

#[tokio::test]
async fn unpinned_completed_project_chat_question_resumes_once_after_answer() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        question_turn(),
        text_turn("Continuing north"),
    ]));
    let garden = garden_with_providers(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![])),
        provider.clone(),
    )
    .await;
    let task = completed_unpinned_task(&garden).await;
    let question = ask_from_project_chat(&garden, task).await;
    let wake = answer_project_chat(&garden, &question).await;
    let input = pending_dispatch(&garden, wake).await;
    assert!(
        matches!(garden.runtime.dispatch_wake(input.clone()).await.unwrap(),
        WakeDispatchOutcome::Dispatched { wake: id } if id == wake)
    );
    assert_wake_consumed(&garden, input).await;
    provider.requests(|requests| {
        assert_eq!(requests.len(), 2);
        let context = format!("{:?}", requests[1].messages);
        assert!(context.contains("Please choose a direction"));
        assert!(context.contains("Which direction?"));
        assert!(context.contains("North"));
    });
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "The Away answer and single project-chat continuation form one public Runtime journey."
)]
async fn project_chat_question_is_answered_and_continued_once_while_away() {
    let root = tempfile::tempdir().unwrap();
    let answer_ids = Arc::new(std::sync::Mutex::new(None));
    let responder_ids = answer_ids.clone();
    let hull_provider = Arc::new(ScriptedProvider::new(Vec::new()).with_responder(
        move |call, _messages| {
            if call == 0 {
                let Some((project, decision, option)) = responder_ids.lock().unwrap().clone()
                else {
                    panic!("project-chat question ids must be set before Away triage")
                };
                tool_turn(
                    "answer",
                    "answer_decision",
                    serde_json::json!({
                        "project_id": project,
                        "decision_id": decision,
                        "option_id": option,
                        "answer": "North",
                        "basis": "North is the selected ordinary option"
                    }),
                )
            } else {
                text_turn("Recorded the choice")
            }
        },
    ));
    let lead_provider = Arc::new(ScriptedProvider::new(vec![
        question_turn(),
        text_turn("Continued north"),
    ]));
    let garden =
        garden_with_providers(root.path(), hull_provider.clone(), lead_provider.clone()).await;
    let task = completed_unpinned_task(&garden).await;
    let question = ask_from_project_chat(&garden, task).await;
    let selected_option = question.request.response_options[0].clone();
    assert_eq!(selected_option.label, "North");
    *answer_ids.lock().unwrap() = Some((
        garden.project.to_string(),
        question.request.id.to_string(),
        selected_option.id.to_string(),
    ));
    let mut changes = garden.runtime.subscribe_changes();
    let policy = garden.runtime.away_policy().await.unwrap();
    garden
        .runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
    let context = DecisionReadContext::for_local_user(vec![garden.project]).unwrap();
    let record = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let Some(record) = garden
                .runtime
                .get_decision(&context, Some(garden.project), question.request.id)
                .await
                .unwrap()
                && record.snapshot.request.state == DecisionState::Answered
            {
                break record;
            }
            changes.recv().await.unwrap();
        }
    })
    .await
    .unwrap();
    let answer = record.answer.expect("automatic answer is persisted");
    assert!(matches!(answer.origin, AnswerOrigin::Automatic { .. }));
    assert_eq!(answer.selected_option, selected_option.id);
    assert_eq!(
        answer.payload,
        DecisionResponsePayload::Choose {
            value: DecisionValue::Text(selected_option.label.clone())
        }
    );
    let expected_response = serde_json::to_value(&answer.payload).unwrap();

    let wakes = garden
        .runtime
        .pending_wakes_due(garden.project, Timestamp::now(), 10)
        .await
        .unwrap();
    let [wake] = wakes.as_slice() else {
        panic!("one project-chat continuation expected")
    };
    let wake = wake.id;
    let input = pending_dispatch(&garden, wake).await;
    assert!(matches!(
        garden.runtime.dispatch_wake(input.clone()).await.unwrap(),
        WakeDispatchOutcome::Dispatched { wake: id } if id == wake
    ));
    assert_wake_consumed(&garden, input).await;
    lead_provider.requests(|requests| {
        assert_eq!(requests.len(), 2);
        let answer_message = requests[1]
            .messages
            .last()
            .expect("one continuation follows the project-chat question");
        assert_eq!(answer_message.role(), Role::User);
        let answer_json = answer_message
            .content()
            .iter()
            .find_map(|block| match block {
                ContentBlock::Text { text } => text.strip_prefix(
                    "The user answered your earlier question for this task. Use this structured response to continue the same work:\n",
                ),
                _ => None,
            })
            .expect("continuation carries a separate structured answer message");
        let answer_context: serde_json::Value = serde_json::from_str(answer_json).unwrap();
        assert_eq!(answer_context["question"].as_str(), Some("Which direction?"));
        assert_eq!(answer_context["selected_option"].as_str(), Some("North"));
        assert_eq!(answer_context["response"], expected_response);
        assert_eq!(
            answer_context["note"].as_str(),
            Some("North is the selected ordinary option")
        );
    });
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
