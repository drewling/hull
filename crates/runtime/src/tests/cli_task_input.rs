use super::*;
use hull_core::{DeliveryPolicy, SeatModelRoute, SeatModelTarget};

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cli_send_pins_full_input_before_route_race_and_retries_same_task_after_reopen() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let route_source = |bytes: &[u8]| {
        SourceRevision::new(
            ProjectRelativePath::new("routes/provider-routes.json").unwrap(),
            ContentHash::sha256(bytes),
        )
    };
    let source_before = route_source(b"route source before preflight");
    let source_after = route_source(b"route source changed after task creation");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    );
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "durable cli input".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .store_call(move |store| {
            store.set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat,
                None,
                0,
                DeliveryPolicy::Automatic,
            )
        })
        .await
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(source_before.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .request_seat_model_change(
            CommandId::new(),
            project,
            seat,
            0,
            SeatModelTarget::Explicit(
                SeatModelRoute::new("scripted-route", source_before.clone()).unwrap(),
            ),
        )
        .await
        .unwrap();

    let changed_runtime = Arc::downgrade(&runtime.inner);
    let task_created = Arc::new(Mutex::new(None));
    let captured_task = task_created.clone();
    let changed_source = source_after.clone();
    *runtime.inner.cli_task_created_hook.lock().unwrap() = Some(Box::new(move |task| {
        *captured_task.lock().unwrap() = Some(task);
        let Some(inner) = changed_runtime.upgrade() else {
            return;
        };
        let Ok(mut registry) = inner.route_registry.write() else {
            return;
        };
        if let Some(settings) = registry.host_settings.as_mut() {
            settings.route_source = Some(changed_source);
        }
    }));

    let authored = "Fix the report without losing this complete request.\nKeep the second line too: preserve this exact input after restart.";
    let command = crate::cli::CliCommand::SeatSend {
        seat: seat.to_string(),
        text: authored.to_owned(),
        route: None,
        source: None,
        effort: None,
        max_output_tokens: None,
    };
    let error = crate::cli::execute(&runtime, project, &root.path().join("artifacts"), &command)
        .await
        .unwrap_err()
        .to_string();
    let task = task_created
        .lock()
        .unwrap()
        .expect("task and exact input commit precedes the forced route change");
    assert!(error.contains(&task.to_string()));
    assert!(error.contains("full request saved"));
    assert!(error.contains("no provider request was sent"));
    assert!(requests.lock().unwrap().is_empty());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let requests_after_restart = Arc::new(Mutex::new(Vec::new()));
    let reopened = test_runtime_with(
        root.path(),
        Arc::new(PromptCaptureProvider {
            requests: requests_after_restart.clone(),
        }),
    );
    reopened
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(source_before.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let recovered = crate::cli::execute(
        &reopened,
        project,
        &root.path().join("artifacts"),
        &crate::cli::CliCommand::TaskInput {
            task: task.to_string(),
            project: None,
        },
    )
    .await
    .unwrap();
    let recovered_messages: Vec<Message> =
        serde_json::from_value(recovered["messages"].clone()).unwrap();
    assert_eq!(recovered_messages.len(), 1);
    let authored_message = recovered_messages[0].clone();
    assert_eq!(authored_message.role(), Role::User);
    assert_eq!(
        authored_message.content(),
        &[ContentBlock::Text {
            text: authored.to_owned(),
        }]
    );

    let retry = crate::cli::CliCommand::SeatRetry {
        seat: seat.to_string(),
        task: task.to_string(),
    };
    let result = crate::cli::execute(&reopened, project, &root.path().join("artifacts"), &retry)
        .await
        .unwrap();
    assert_eq!(result["task"], task.to_string());
    {
        let requests = requests_after_restart.lock().unwrap();
        assert_eq!(requests.len(), 1, "retry dispatches the saved input once");
        assert!(requests[0].contains(&authored_message));
    }

    let snapshot = reopened
        .store_call(move |store| store.startup_snapshot(project, 100))
        .await
        .unwrap();
    assert_eq!(snapshot.obligations.len(), 1);
    assert_eq!(
        snapshot
            .obligations
            .iter()
            .filter(|item| item.task == task)
            .count(),
        1,
        "retry reuses the original queue item"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
