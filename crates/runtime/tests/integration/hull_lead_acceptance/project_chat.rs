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

#[tokio::test]
async fn unpinned_completed_project_chat_question_resumes_once_after_answer() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "ask",
            "project.ask_user",
            serde_json::json!({
                "question": "Which direction?", "options": ["North", "South"]
            }),
        ),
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
    let wakes = garden
        .runtime
        .pending_wakes_due(garden.project, Timestamp::now(), 10)
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].id, wake);
    let input = WakeDispatchInput {
        project: Some(garden.project),
        wake: wakes[0].clone(),
        generate_command_id: CommandId::new(),
        route: Some(RouteId::from("lead-route")),
        effort: None,
        max_output_tokens: None,
    };
    assert!(
        matches!(garden.runtime.dispatch_wake(input.clone()).await.unwrap(),
        WakeDispatchOutcome::Dispatched { wake: id } if id == wake)
    );
    assert!(garden.runtime.dispatch_wake(input).await.is_err());
    assert!(
        garden
            .runtime
            .pending_wakes_due(garden.project, Timestamp::now(), 10)
            .await
            .unwrap()
            .is_empty()
    );
    provider.requests(|requests| {
        assert_eq!(requests.len(), 2);
        let context = format!("{:?}", requests[1].messages);
        assert!(context.contains("Please choose a direction"));
        assert!(context.contains("Which direction?"));
        assert!(context.contains("North"));
    });
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
