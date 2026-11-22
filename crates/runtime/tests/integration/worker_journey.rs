use std::{fs, sync::Arc, time::Duration};

use hull_core::{
    Actor, AnswerOrigin, CommandId, ContentBlock, DecisionAnswer, DecisionResponsePayload,
    DecisionValue, Message, MessageId, ProjectId, Role, RunId, RunState, Scope, SeatId,
    SeatModelRoute, SeatModelTarget, TaskId, Timestamp, WakeId,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    AnswerDecisionInput, DecisionInboxFilter, DecisionReadContext, DeliverSeatMessageInput,
    HostProviderRouteSettings, ProviderRegistration, Runtime, RuntimeChange, SeatMessageExecution,
    ShutdownMode, ToolRegistration, WakeDispatchInput, WakeDispatchOutcome,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use hull_store::Store;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise the complete scripted multi-seat question and answer journey."
)]
async fn worker_answer_continues_once_through_project_lead_to_hull() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let worker = SeatId::new();
    let hull_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "hull-delegate",
            "send_message",
            serde_json::json!({"project_id": project, "text":"Prepare the garden"}),
        ),
        text_turn("Delegated to the project lead"),
        text_turn("The garden is ready"),
    ]));
    let lead_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "lead-delegate",
            "send_message",
            serde_json::json!({"project_id": project, "seat_id": worker, "text":"Prepare the garden"}),
        ),
        text_turn("Asked the worker"),
        tool_turn(
            "lead-report",
            "send_message",
            serde_json::json!({"to":"hull", "text":"The worker planted tomatoes"}),
        ),
        text_turn("Reported to Hull"),
    ]));
    let worker_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "worker-question",
            "project.ask_user",
            serde_json::json!({"question":"Plant tomatoes?", "options":["Yes", "No"]}),
        ),
        tool_turn(
            "worker-report",
            "send_message",
            serde_json::json!({"to":"Lead", "text":"Planted tomatoes after Yes"}),
        ),
        text_turn("Reported to the project lead"),
    ]));
    let providers = [
        ("journey-hull", hull_provider.clone()),
        ("journey-lead", lead_provider.clone()),
        ("journey-worker", worker_provider.clone()),
    ];
    let routes = providers
        .iter()
        .map(|(id, _)| {
            Route::new(
                RouteId::from(*id),
                ProviderId::from(*id),
                "https://example.invalid",
                "scripted",
                None,
            )
        })
        .collect();
    let registrations = providers
        .iter()
        .map(|(id, adapter)| ProviderRegistration {
            id: ProviderId::from(*id),
            name: (*id).into(),
            adapter: adapter.clone(),
        })
        .collect();
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        routes,
        registrations,
        vec![ToolRegistration::project_send_message(project)],
        None,
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("journey-hull")),
            configured_routes: providers.iter().map(|(id, _)| RouteId::from(*id)).collect(),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .create_project(project, "Garden".into(), root.path().into())
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    runtime
        .create_seat(project, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    for (seat, route) in [(lead, "journey-lead"), (worker, "journey-worker")] {
        let revision = runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .revision;
        runtime
            .request_seat_model_change(
                project,
                seat,
                revision,
                SeatModelTarget::Explicit(SeatModelRoute::new(route).unwrap()),
            )
            .await
            .unwrap();
    }

    let mut changes = runtime.subscribe_changes();
    let mut admitted = runtime.subscribe_run_admitted();
    let host_run = RunId::new();
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Prepare the garden".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: host_run,
                    work: None,
                    route: RouteId::from("journey-hull"),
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
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let RuntimeChange::Run(change) = changes.recv().await.unwrap()
                && change.owner == worker
                && change.state == Some(RunState::Completed)
            {
                break;
            }
        }
    })
    .await
    .expect("worker question turn completed");

    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let inbox = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    let question = &inbox.decisions[0].request;
    assert_eq!(question.origin.requester, worker);
    assert_eq!(question.question, "Plant tomatoes?");
    let worker_task = question.origin.task.unwrap();
    let answer_option = question
        .response_options
        .iter()
        .find(|option| option.label == "Yes")
        .unwrap();
    let wake = WakeId::new();
    runtime
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: question.id,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: answer_option.id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("Yes".into()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: Some(wake),
        })
        .await
        .unwrap();
    let wakes = runtime
        .pending_wakes_due(project, Timestamp::now(), 10)
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].id, wake);
    assert!(matches!(
        runtime.dispatch_wake(WakeDispatchInput {
            project: Some(project),
            wake: wakes[0].clone(),
            route: Some(RouteId::from("journey-worker")),
            effort: None,
            max_output_tokens: None,
        }).await.unwrap(),
        WakeDispatchOutcome::Dispatched { wake: dispatched } if dispatched == wake
    ));
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let RuntimeChange::Run(change) = changes.recv().await.unwrap()
                && change.owner == runtime.hull_seat_id()
                && change.run != host_run
                && change.state == Some(RunState::Completed)
            {
                break;
            }
        }
    })
    .await
    .expect("Hull received the lead report");
    assert_eq!(
        runtime
            .work_snapshot(project, worker_task, 100)
            .await
            .unwrap()
            .state,
        hull_core::TaskState::Completed
    );
    assert!(
        runtime
            .pending_wakes_due(project, Timestamp::now(), 10)
            .await
            .unwrap()
            .is_empty()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let mut owners = Vec::new();
    while let Ok(event) = admitted.try_recv() {
        owners.push(event.owner);
    }
    assert_eq!(
        owners
            .iter()
            .filter(|owner| **owner == runtime.hull_seat_id())
            .count(),
        2
    );
    assert_eq!(owners.iter().filter(|owner| **owner == lead).count(), 2);
    assert_eq!(owners.iter().filter(|owner| **owner == worker).count(), 2);
    assert_eq!(owners.len(), 6);
    worker_provider.requests(|requests| {
        assert_eq!(requests.len(), 3);
        let answer = requests[1]
            .messages
            .iter()
            .filter(|message| message.role() == Role::User)
            .flat_map(Message::content)
            .find_map(|block| match block {
                ContentBlock::Text { text } => text.strip_prefix(
                    "The user answered your earlier question for this task. Use this structured response to continue the same work:\n",
                ),
                _ => None,
            })
            .expect("worker receives the answer continuation");
        let answer: serde_json::Value = serde_json::from_str(answer).unwrap();
        assert_eq!(answer["question"], "Plant tomatoes?");
        assert_eq!(answer["selected_option"], "Yes");
        let response: DecisionResponsePayload = serde_json::from_value(answer["response"].clone()).unwrap();
        assert_eq!(response, DecisionResponsePayload::Choose { value: DecisionValue::Text("Yes".into()) });
    });
    lead_provider.requests(|requests| {
        assert_eq!(requests.len(), 4);
        assert!(format!("{:?}", requests[2].messages).contains("Planted tomatoes after Yes"));
    });
    hull_provider.requests(|requests| {
        assert_eq!(requests.len(), 3);
        assert!(format!("{:?}", requests[2].messages).contains("The worker planted tomatoes"));
    });
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Reproduce a completed worker task whose result the global Hull tool set cannot read."
)]
async fn hull_global_chat_reads_result_and_rejects_a_wrong_project_task_pair() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let worker = SeatId::new();
    let task = TaskId::new();
    let other_project = ProjectId::new();
    let other_root = root.path().join("other-project");
    fs::create_dir(&other_root).unwrap();
    let host_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "read-worker-result",
            "project.read_task_result",
            serde_json::json!({"project_id": project, "task_id": task}),
        ),
        tool_turn(
            "read-wrong-project-task",
            "project.read_task_result",
            serde_json::json!({"project_id": other_project, "task_id": task}),
        ),
        text_turn("The project/task mismatch was rejected."),
    ]));
    let worker_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "worker-host-selector",
            "project.read_task_result",
            serde_json::json!({"project_id": other_project, "task_id": task}),
        ),
        text_turn("The worker completed with the requested result."),
    ]));
    let providers = [
        ("result-hull", host_provider.clone()),
        ("result-worker", worker_provider.clone()),
    ];
    let routes = providers
        .iter()
        .map(|(id, _)| {
            Route::new(
                RouteId::from(*id),
                ProviderId::from(*id),
                "https://example.invalid",
                "scripted",
                None,
            )
        })
        .collect();
    let registrations = providers
        .iter()
        .map(|(id, adapter)| ProviderRegistration {
            id: ProviderId::from(*id),
            name: (*id).into(),
            adapter: adapter.clone(),
        })
        .collect();
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        routes,
        registrations,
        vec![ToolRegistration::project_read_task_result(project)],
        None,
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("result-hull")),
            configured_routes: providers.iter().map(|(id, _)| RouteId::from(*id)).collect(),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .create_project(project, "Garden".into(), root.path().into())
        .await
        .unwrap();
    runtime
        .create_project(other_project, "Other".into(), other_root)
        .await
        .unwrap();
    runtime
        .create_seat(project, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Return the result".into(), worker)
        .await
        .unwrap();
    runtime
        .generate(
            worker,
            hull_runtime::SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::of_project(project), task)),
                route: RouteId::from("result-worker"),
                max_output_tokens: None,
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Complete the task and report the result.".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    worker_provider.requests(|requests| {
        assert_eq!(requests.len(), 2);
        let outcomes: Vec<_> = requests[1]
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result.outcome()),
                _ => None,
            })
            .collect();
        assert!(outcomes.iter().any(|outcome| matches!(
            outcome,
            hull_core::ToolOutcome::Error { code, .. }
                if code == "invalid_tool_arguments"
        )));
    });
    host_provider.requests(|requests| {
        assert_eq!(
            requests.len(),
            0,
            "the host starts only after the worker completes"
        );
    });
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Read the completed worker result.".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: RouteId::from("result-hull"),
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
    host_provider.requests(|requests| {
        assert_eq!(requests.len(), 3);
        let reader = requests[0]
            .tools
            .iter()
            .find(|tool| tool.name == "project.read_task_result")
            .expect("Hull has a task-result reader");
        assert_eq!(
            reader.schema["required"],
            serde_json::json!(["project_id", "task_id"])
        );
        let first_result: Vec<_> = requests[1]
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result.outcome()),
                _ => None,
            })
            .collect();
        assert!(first_result.iter().any(|outcome| matches!(
            outcome,
            hull_core::ToolOutcome::Success { content }
                if content.iter().any(|block| matches!(
                    block,
                    ContentBlock::Text { text }
                        if text.contains("The worker completed with the requested result.")
                ))
        )));
        let wrong_pair: Vec<_> = requests[2]
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result.outcome()),
                _ => None,
            })
            .collect();
        assert!(wrong_pair.iter().any(|outcome| matches!(
            outcome,
            hull_core::ToolOutcome::Error { code, .. }
                if code == "task_result_unavailable"
        )));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
