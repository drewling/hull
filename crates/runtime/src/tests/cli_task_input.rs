use super::*;
use futures_util::stream;
use hull_core::{DeliveryPolicy, SeatModelRoute, SeatModelTarget};

type RequestObservation = (String, Option<ProviderEffort>, Option<u32>, Vec<Message>);

struct RequestCaptureProvider {
    requests: Arc<Mutex<Vec<RequestObservation>>>,
}

impl Provider for RequestCaptureProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let requests = self.requests.clone();
        let observed = (
            request.route().id.as_str().to_owned(),
            request.effort(),
            request.max_output_tokens(),
            request.messages().to_vec(),
        );
        Box::pin(async move {
            requests.lock().unwrap().push(observed);
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta("retry accepted".into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cli_send_pins_full_input_before_route_race_and_persists_it_after_reopen() {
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
        effort: Some(ProviderEffort::Low),
        max_output_tokens: Some(128),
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

    let reopened = test_runtime_with(root.path(), Arc::new(ScriptedProvider { calls: None }));
    let recovered = reopened.task_execution_input(project, task).await.unwrap();
    let recovered_messages = recovered.messages;
    assert_eq!(recovered_messages.len(), 1);
    let authored_message = recovered_messages[0].clone();
    assert_eq!(authored_message.role(), Role::User);
    assert_eq!(
        authored_message.content(),
        &[ContentBlock::Text {
            text: authored.to_owned(),
        }]
    );

    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cli_slash_send_pins_expansion_and_reuses_authored_message_once() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let commands = project_root.join(".agents/commands");
    std::fs::create_dir_all(&commands).unwrap();
    std::fs::write(project_root.join("notes.txt"), "notes from the project").unwrap();
    std::fs::write(
        commands.join("say.md"),
        "Say hello to $1 using this project note:\n@notes.txt",
    )
    .unwrap();
    std::fs::write(commands.join("broken.md"), [0xff]).unwrap();

    let project = ProjectId::new();
    let seat = SeatId::new();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(RequestCaptureProvider {
            requests: requests.clone(),
        }),
    );
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "slash transcript".into(),
            root: Some(project_root),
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
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes/provider-routes.json").unwrap(),
        ContentHash::sha256(b"scripted test route"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(route_source.clone()),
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
            SeatModelTarget::Explicit(SeatModelRoute::new("scripted-route", route_source).unwrap()),
        )
        .await
        .unwrap();

    let result = crate::cli::execute(
        &runtime,
        project,
        &root.path().join("artifacts"),
        &crate::cli::CliCommand::SeatSend {
            seat: seat.to_string(),
            text: "/say Bob @notes.txt".into(),
            route: None,
            source: None,
            effort: None,
            max_output_tokens: None,
        },
    )
    .await
    .unwrap();
    let task = serde_json::from_value::<TaskId>(result["task"].clone()).unwrap();
    let authored = runtime.task_execution_input(project, task).await.unwrap();
    assert_eq!(authored.messages.len(), 1);
    assert!(matches!(
        &authored.messages[0].content()[0],
        ContentBlock::Text { text }
            if text.contains("<hull-command name=\"/say\" source=\"project\">")
                && text.contains("Say hello to Bob")
                && text.contains("notes from the project")
    ));
    assert!(matches!(
        &authored.messages[0].content()[1],
        ContentBlock::Text { text } if text == "/say Bob @notes.txt"
    ));
    {
        let captured = requests.lock().unwrap();
        assert_eq!(captured.len(), 1);
        assert!(captured[0].3.contains(&authored.messages[0]));
    }

    let malformed = crate::cli::execute(
        &runtime,
        project,
        &root.path().join("artifacts"),
        &crate::cli::CliCommand::SeatSend {
            seat: seat.to_string(),
            text: "/broken".into(),
            route: None,
            source: None,
            effort: None,
            max_output_tokens: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(malformed.to_string(), "command content could not be read");
    assert_eq!(
        requests.lock().unwrap().len(),
        1,
        "malformed command is rejected before provider dispatch"
    );

    let follow_up = crate::cli::execute(
        &runtime,
        project,
        &root.path().join("artifacts"),
        &crate::cli::CliCommand::SeatSend {
            seat: seat.to_string(),
            text: "Follow up".into(),
            route: None,
            source: None,
            effort: None,
            max_output_tokens: None,
        },
    )
    .await
    .unwrap();
    assert!(follow_up["completed"].as_bool().unwrap());
    {
        let captured = requests.lock().unwrap();
        assert_eq!(captured.len(), 2);
        assert_eq!(
            captured[1]
                .3
                .iter()
                .filter(|message| message.id() == authored.messages[0].id())
                .count(),
            1,
            "completed history merges task input and transcript by message ID"
        );
    }

    let follow_up_task = serde_json::from_value::<TaskId>(follow_up["task"].clone()).unwrap();
    let history = runtime.seat_transcript_runs(project, seat).await.unwrap();
    assert_eq!(history.len(), 2);
    let newest_run = runtime
        .latest_run_for_task(project, follow_up_task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(history[0].run, newest_run.context.run);
    assert_eq!(history[0].task, follow_up_task);
    assert!(matches!(
        history[0].user_messages.as_slice(),
        [message] if matches!(
            message.content().first(),
            Some(ContentBlock::Text { text }) if text == "Follow up"
        )
    ));
    assert_eq!(history[1].task, task);
    assert_eq!(history[1].user_messages, authored.messages);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cli_model_command_selects_only_configured_routes() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = test_runtime(root.path());
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "headless model selection".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;

    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes/provider-routes.json").unwrap(),
        ContentHash::sha256(b"scripted test route"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(route_source),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let selection_before = runtime.seat_model_selection(project, seat).await.unwrap();
    let seat_id = seat.to_string();
    let command = |text: &str| crate::cli::CliCommand::SeatSend {
        seat: seat_id.clone(),
        text: text.to_owned(),
        route: None,
        source: None,
        effort: None,
        max_output_tokens: None,
    };
    let artifact_root = root.path().join("artifacts");
    let output = crate::cli::execute(
        &runtime,
        project,
        &artifact_root,
        &command("/model scripted-route"),
    )
    .await
    .unwrap();
    assert_eq!(output["route_id"], "scripted-route");
    assert_eq!(
        output["message"],
        "Model selection saved for the next turn."
    );

    let selection_after = runtime.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(
        selection_after.selection.revision,
        selection_before.selection.revision + 1
    );
    assert!(matches!(
        &selection_after.selection.current,
        SeatModelTarget::Explicit(route) if route.route_id == "scripted-route"
    ));

    for (text, expected_error) in [
        ("/model", "/model needs one configured route ID"),
        (
            "/model unknown-route",
            "configured route unknown-route was not found or is unavailable",
        ),
        (
            "/model scripted-route extra",
            "/model takes exactly one configured route ID",
        ),
    ] {
        let error = crate::cli::execute(&runtime, project, &artifact_root, &command(text))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected_error), "unexpected error: {error}");
        assert_eq!(
            runtime
                .seat_model_selection(project, seat)
                .await
                .unwrap()
                .selection
                .revision,
            selection_after.selection.revision,
            "invalid model requests must not change the saved selection"
        );
    }

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
