use super::host_away::{ask_while_present, configured, dispatch_once};
use super::*;
use hull_core::{Actor, AwayIntervalId, DecisionState, PresenceMode, SetPresenceInput, Timestamp};
use hull_runtime::{DecisionReadContext, WakeDispatchInput};

async fn project_worker(
    runtime: &Runtime,
    root: &std::path::Path,
) -> (ProjectId, SeatId, hull_core::TaskId) {
    // Exercise the worker answer independently of the automatic Hull triage path.
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings::default())
        .unwrap();
    let project = ProjectId::new();
    let worker = SeatId::new();
    let task = hull_core::TaskId::new();
    let path = root.join("project");
    std::fs::create_dir(&path).unwrap();
    runtime
        .create_project(CommandId::new(), project, "Project".into(), path)
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            worker,
            "Worker".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    runtime
        .create_task(
            CommandId::new(),
            project,
            task,
            "Answer question".into(),
            worker,
        )
        .await
        .unwrap();
    runtime
        .register_host_project_context(root, project)
        .await
        .unwrap();
    (project, worker, task)
}

async fn send_worker_answer(
    runtime: &Runtime,
    project: ProjectId,
    worker: SeatId,
    task: hull_core::TaskId,
) {
    runtime
        .generate(
            worker,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((hull_core::Scope::of_project(project), task)),
                route: RouteId::from("host-away"),
                max_output_tokens: None,
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Answer the waiting question".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
}

fn set_away_before_open(root: &std::path::Path) {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let policy = store.away_policy().unwrap();
    store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .unwrap();
}

#[tokio::test]
async fn project_worker_answers_host_question_and_continues_once() {
    let root = tempfile::tempdir().unwrap();
    let snapshot = ask_while_present(root.path()).await;
    let decision = snapshot.request.id;
    let option = snapshot.request.response_options[0].id;
    set_away_before_open(root.path());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "answer",
            "answer_decision",
            serde_json::json!({
                "project_id": null, "decision_id": decision, "option_id": option,
                "answer": "North", "basis": "Matches the user's choice"
            }),
        ),
        text_turn("Answered"),
        text_turn("Continuing north"),
    ]));
    let runtime = configured(root.path(), provider.clone());
    let (project, worker, task) = project_worker(&runtime, root.path()).await;
    send_worker_answer(&runtime, project, worker, task).await;
    let context = DecisionReadContext::for_local_user_including_host(Vec::new());
    let result = runtime
        .get_decision(&context, None, decision)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.snapshot.request.state, DecisionState::Answered);
    let wakes = runtime
        .pending_host_wakes_due_page(Timestamp::now(), None, 10)
        .await
        .unwrap()
        .wakes;
    assert_eq!(wakes.len(), 1);
    dispatch_once(
        &runtime,
        WakeDispatchInput {
            project: None,
            wake: wakes[0].clone(),
            route: Some(RouteId::from("host-away")),
            effort: None,
            max_output_tokens: None,
        },
    )
    .await;
    assert!(
        runtime
            .pending_host_wakes_due_page(Timestamp::now(), None, 10)
            .await
            .unwrap()
            .wakes
            .is_empty()
    );
    assert_eq!(provider.request_count(), 3);
    provider.requests(|requests| {
        assert!(requests[2].messages.iter().any(|message| message.role() == Role::User
            && message.content().iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("North")))));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
