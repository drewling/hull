use super::*;
use hull_core::{
    Actor, AnswerOrigin, CreateWorkInput, DecisionAnswer, DecisionResponsePayload, DecisionValue,
    Scope, TaskId, Timestamp, WakeId,
};
use hull_runtime::{
    AnswerDecisionInput, DecisionInboxFilter, DecisionReadContext, WakeDispatchInput,
    WakeDispatchOutcome,
};

async fn completed_unpinned_task(garden: &Garden) -> TaskId {
    let task = TaskId::new();
    garden
        .runtime
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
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
        .complete_work_with_evidence(
            CommandId::new(),
            garden.project,
            task,
            garden.lead,
            vec![evidence],
        )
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
        .send_to_seat(DeliverSeatMessageInput {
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
        })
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
            expected_revision: question.request.revision,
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
        generate_command_id: CommandId::new(),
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
                hull_store::DecisionReadScope::new(Actor::User, &[project], false, Some(project)),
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
