use super::*;
use hull_core::{
    Actor, AnswerOrigin, AwayIntervalId, CreateWorkInput, DecisionAnswer, DecisionResponsePayload,
    DecisionState, DecisionValue, PresenceMode, Scope, SetPresenceInput, TaskId, Timestamp, WakeId,
};
use hull_runtime::{
    AnswerDecisionInput, DecisionInboxFilter, DecisionReadContext, WakeDispatchInput,
    WakeDispatchOutcome,
};

async fn completed_task(garden: &Garden) -> TaskId {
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
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Do the requested work.".into(),
                }],
            )],
        })
        .await
        .unwrap();
    let evidence = garden
        .runtime
        .write_work_evidence_artifact(
            garden.project,
            hull_core::RunId::new(),
            &Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "Earlier evidence".into(),
                }],
            ),
        )
        .await
        .unwrap();
    garden
        .runtime
        .complete_work_with_evidence(garden.project, task, garden.lead, vec![evidence])
        .await
        .unwrap();
    task
}

async fn ask_from_project_chat(garden: &Garden, task: TaskId) -> hull_core::DecisionSnapshot {
    let source_run = RunId::new();
    garden
        .runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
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
    let task = completed_task(&garden).await;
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
    let task = completed_task(&garden).await;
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
                    "Hull in Away mode answered your earlier question for this task. Use this structured response to continue the same work:\n",
                ),
                _ => None,
            })
            .expect("continuation carries a separate structured answer message");
        let answer_context: serde_json::Value = serde_json::from_str(answer_json).unwrap();
        assert_eq!(answer_context["source"], "away");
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
