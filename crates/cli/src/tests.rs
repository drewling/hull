use super::*;
use hull_runtime::{
    HostProviderRouteSettings, ProviderId, ProviderRegistration, Route, RouteId, ShutdownMode,
};
use serde_json::json;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

mod pipe_requests;

#[cfg(unix)]
#[tokio::test]
async fn init_rejects_a_project_root_replaced_by_a_symlink() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let (runtime, _) = open_runtime(directory.path()).await.unwrap();
    let root = directory.path().join("project");
    let outside = directory.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("AGENTS.md"), "private instructions").unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(project, "Preview".into(), root.clone())
        .await
        .unwrap();
    fs::rename(&root, directory.path().join("original")).unwrap();
    symlink(&outside, &root).unwrap();

    let error = init::dispatch(&runtime, project, None, "/init")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("read project root"));
    assert!(!error.to_string().contains("private instructions"));
    assert_eq!(
        fs::read_to_string(outside.join("AGENTS.md")).unwrap(),
        "private instructions"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cli_slash_send_uses_runtime_discovery_and_keeps_the_original_message() {
    let data_dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    fs::create_dir_all(workspace.path().join(".agents/commands")).unwrap();
    fs::write(
        workspace.path().join(".agents/commands/review.md"),
        "Review the project request: $ARGUMENTS\n---\nThen summarize the findings.",
    )
    .unwrap();
    let (runtime, _) = open_runtime(data_dir.path()).await.unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(
            project,
            "Command fixture".to_owned(),
            workspace.path().to_path_buf(),
        )
        .await
        .unwrap();

    let message = message_for_send(&runtime, project, "/review inspect logging")
        .await
        .unwrap();
    assert_eq!(message.content().len(), 2);
    assert!(matches!(
        &message.content()[0],
        hull_core::ContentBlock::Text { text } if text.contains("Review the project request: inspect logging")
            && text.contains("Then summarize the findings.")
    ));
    assert!(matches!(
        &message.content()[1],
        hull_core::ContentBlock::Text { text } if text == "/review inspect logging"
    ));
    assert_eq!(
        message_for_send(&runtime, project, "/compact 'unclosed")
            .await
            .unwrap_err()
            .to_string(),
        "built-in command /compact is not supported by seat send; use /help for available CLI operations"
    );
    assert_eq!(
        message_for_send(&runtime, project, "/help")
            .await
            .unwrap_err()
            .to_string(),
        "built-in command /help is not supported by seat send; use /help for available CLI operations"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_send_to_a_busy_seat_is_delivered_once_the_way_the_app_sends_it() {
    use hull_runtime::testing::{ScriptedProvider, text_turn, tool_turn};
    use std::sync::Arc;

    let directory = tempfile::tempdir().unwrap();
    let data = directory.path();
    let (started, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let (later_started, later_release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn("read", "project.read_file", json!({"path": "note.txt"})),
            text_turn("first done"),
            text_turn("second working"),
            text_turn("own turn done"),
        ])
        .with_gate_at_call(0, started.clone(), release.clone())
        .with_gate_at_call(2, later_started.clone(), later_release.clone()),
    );
    let runtime = Runtime::open_with_providers(
        data,
        vec![Route::new(
            RouteId::from("primary"),
            ProviderId::from("primary"),
            "https://primary.invalid",
            "scripted-model",
            None,
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("primary"),
            name: "primary".into(),
            adapter: provider.clone(),
        }],
    )
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("primary")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let (project, seat) = (ProjectId::new(), SeatId::new());
    fs::write(data.join("note.txt"), "note").unwrap();
    runtime
        .create_project(project, "Busy".into(), data.to_owned())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    let artifacts = data.join("artifacts");
    let left = CancellationToken::new();
    let send = |text: &str| {
        let (runtime, artifacts) = (runtime.clone(), artifacts.clone());
        let cancellation = if text == "left" {
            left.clone()
        } else {
            CancellationToken::new()
        };
        let command = CliCommand::SeatSend {
            seat: seat.to_string(),
            text: text.into(),
            route: None,
            effort: None,
            max_output_tokens: None,
        };
        tokio::spawn(async move {
            seat_send::send(&runtime, project, &artifacts, &command, &cancellation).await
        })
    };
    let waiting = || async {
        while runtime
            .queued_seat_messages(Some(project), seat)
            .unwrap()
            .is_empty()
        {
            tokio::task::yield_now().await;
        }
    };

    // By default the running turn reads the follow-up at its next model call.
    let first = send("first request");
    started.notified().await;
    let follow_up = send("follow-up");
    waiting().await;
    release.notify_one();
    let follow_up = follow_up.await.unwrap().unwrap();
    assert_eq!(follow_up["steered"], true);
    let first = first.await.unwrap().unwrap();
    assert_eq!(follow_up["task"], first["task"]);

    // With the setting off it takes a turn of its own.
    fs::write(
        data.join("preferences.json"),
        r#"{"steer_busy_messages":false}"#,
    )
    .unwrap();
    let second = send("second request");
    later_started.notified().await;
    // A caller that leaves takes its waiting message with it.
    let abandoned = send("left");
    waiting().await;
    left.cancel();
    assert!(abandoned.await.unwrap().is_err());
    let queued = send("queued follow-up");
    waiting().await;
    later_release.notify_one();
    second.await.unwrap().unwrap();
    assert_eq!(queued.await.unwrap().unwrap()["completed"], true);

    provider.requests(|requests| {
        assert_eq!(requests.len(), 4);
        for (text, call) in [("follow-up", 1), ("queued follow-up", 3)] {
            let delivered = |index: usize| {
                requests[index]
                    .messages
                    .iter()
                    .filter(|message| {
                        matches!(message.content(), [hull_core::ContentBlock::Text { text: sent }] if sent == text)
                    })
                    .count()
            };
            assert_eq!((delivered(call - 1), delivered(call)), (0, 1), "{text}");
        }
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[test]
fn pipe_usage_delta_reports_cost_only_when_every_response_was_priced() {
    let mut before = hull_core::UsageTotals::empty(hull_core::SeatId::new());
    before.input_tokens = 2;
    before.responses = 1;
    before.priced_responses = 1;
    before.cost_microusd = 10;
    let mut after = before;
    after.input_tokens = 5;
    after.output_tokens = 8;
    after.responses = 2;
    after.priced_responses = 2;
    after.cost_microusd = 25;

    let delta = usage_delta(&before, &after);
    assert_eq!(delta["tokens"]["input"], 3);
    assert_eq!(delta["tokens"]["output"], 8);
    assert_eq!(delta["cost_microusd"], 15);

    after.priced_responses = 1;
    assert!(usage_delta(&before, &after)["cost_microusd"].is_null());
}

#[tokio::test]
async fn answer_by_id_reaches_an_open_question_after_a_page_of_set_aside_questions() {
    use hull_core::{ProjectId, SeatId, WorkDismissalIdentity, WorkDismissalKind};
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = hull_store::Store::open(root.path().join("hull.sqlite")).unwrap();
    store
        .create_project(project, "Garden", root.path())
        .unwrap();
    store
        .create_seat(project, seat, "Builder", "worker")
        .unwrap();
    let ask = || {
        hull_runtime::testing::create_question(&store, project, seat)
            .unwrap()
            .answer
    };
    let aside = (0..100)
        .map(|_| WorkDismissalIdentity {
            work_id: ask().decision.to_string(),
            revision: 1,
        })
        .collect();
    store
        .set_work_dismissals(Some(project), &aside, WorkDismissalKind::Inbox, true)
        .unwrap();
    let active = ask();
    drop(store);
    let runtime = Runtime::open_local(root.path()).await.unwrap();
    let id = active.decision.to_string();
    let option = active.selected_option.to_string();
    let first = inbox::inbox(&runtime, project).await.unwrap();
    assert!(first["next_after_id"].is_string());
    assert!(!first.to_string().contains(&id));
    inbox::answer_inbox(&runtime, project, &id, &option, Some("Keep"))
        .await
        .unwrap();
    assert!(
        inbox::answer_inbox(&runtime, project, &id, &option, Some("Keep"))
            .await
            .is_err()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
