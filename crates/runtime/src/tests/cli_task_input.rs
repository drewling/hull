use super::*;
use futures_util::stream;
use hull_core::{DeliveryPolicy, SeatModelRoute, SeatModelTarget};

type RetryRequestObservation = (String, Option<ProviderEffort>, Option<u32>, Vec<Message>);

struct RetryRequestCaptureProvider {
    requests: Arc<Mutex<Vec<RetryRequestObservation>>>,
}

impl Provider for RetryRequestCaptureProvider {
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

    let requests_after_restart = Arc::new(Mutex::new(Vec::new()));
    let reopened = test_runtime_with(
        root.path(),
        Arc::new(RetryRequestCaptureProvider {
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
        assert_eq!(requests[0].0, "scripted-route");
        assert_eq!(requests[0].1, Some(ProviderEffort::Low));
        assert_eq!(requests[0].2, Some(128));
        assert!(requests[0].3.contains(&authored_message));
    }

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
        Arc::new(RetryRequestCaptureProvider {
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
#[allow(clippy::too_many_lines)]
async fn explicit_route_retry_preserves_authored_options_after_route_race_and_reopen() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let config = r#"{"default_route":"scripted-route","routes":[{"id":"scripted-route","provider_id":"scripted-config","provider":"openai","endpoint":"https://api.openai.com/v1","model":"fixture-model","effort":"medium","max_output_tokens":222}]}"#;
    std::fs::write(root.path().join("provider-routes.json"), config).unwrap();
    let source_before = SourceRevision::new(
        ProjectRelativePath::new("hull-cli/provider-routes.json").unwrap(),
        ContentHash::sha256(config.as_bytes()),
    );
    let source_after = SourceRevision::new(
        ProjectRelativePath::new("hull-cli/provider-routes.json").unwrap(),
        ContentHash::sha256(b"changed host provider route config"),
    );
    let requests_before_retry = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(RetryRequestCaptureProvider {
            requests: requests_before_retry.clone(),
        }),
    );
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "explicit retry options".into(),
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

    let changed_runtime = Arc::downgrade(&runtime.inner);
    let task_created = Arc::new(Mutex::new(None));
    let captured_task = task_created.clone();
    let changed_source = source_after.clone();
    *runtime.inner.cli_task_created_hook.lock().unwrap() = Some(Box::new(move |task| {
        *captured_task.lock().unwrap() = Some(task);
        let Some(inner) = changed_runtime.upgrade() else {
            return;
        };
        if let Ok(mut registry) = inner.route_registry.write()
            && let Some(settings) = registry.host_settings.as_mut()
        {
            settings.route_source = Some(changed_source);
        }
    }));

    let authored = "Use the specified route and preserve the exact request options.";
    let send = crate::cli::CliCommand::SeatSend {
        seat: seat.to_string(),
        text: authored.to_owned(),
        route: Some("scripted-route".to_owned()),
        source: None,
        effort: Some(ProviderEffort::High),
        max_output_tokens: Some(333),
    };
    let error = crate::cli::execute(&runtime, project, &root.path().join("artifacts"), &send)
        .await
        .unwrap_err()
        .to_string();
    let task = task_created
        .lock()
        .unwrap()
        .unwrap_or_else(|| panic!("task is atomically pinned before race: {error}"));
    assert!(error.contains(&task.to_string()));
    assert!(error.contains("no provider request was sent"));
    assert!(requests_before_retry.lock().unwrap().is_empty());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let requests_after_restart = Arc::new(Mutex::new(Vec::new()));
    let reopened = test_runtime_with(
        root.path(),
        Arc::new(RetryRequestCaptureProvider {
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
    {
        let mut registry = reopened.inner.route_registry.write().unwrap();
        registry.host_settings.as_mut().unwrap().route_source = Some(source_after);
    }
    let unavailable = crate::cli::execute(
        &reopened,
        project,
        &root.path().join("artifacts"),
        &crate::cli::CliCommand::SeatRetry {
            seat: seat.to_string(),
            task: task.to_string(),
        },
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(unavailable.contains("before generation admission"));
    assert!(requests_after_restart.lock().unwrap().is_empty());
    {
        let mut registry = reopened.inner.route_registry.write().unwrap();
        registry.host_settings.as_mut().unwrap().route_source = Some(source_before);
    }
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
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].0, "scripted-route");
        assert_eq!(requests[0].1, Some(ProviderEffort::High));
        assert_eq!(requests[0].2, Some(333));
        assert!(requests[0].3.iter().any(|message| {
            message
                .content()
                .iter()
                .any(|block| matches!(block, ContentBlock::Text { text } if text == authored))
        }));
    }
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn legacy_task_input_remains_inspectable_when_retry_options_are_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let authored = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Inspect this legacy task input".into(),
        }],
    );
    let runtime = test_runtime_with(root.path(), Arc::new(ScriptedProvider { calls: None }));
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "legacy task input".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    let artifact = runtime
        .write_task_execution_input_artifact(project, task, vec![authored.clone()])
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTaskWithInput {
            command_id: CommandId::new(),
            project,
            task,
            title: "legacy request".into(),
            queue_item: Some(QueueItemId::new()),
            owner: seat,
            input: artifact,
        })
        .await
        .unwrap();

    let retry_error = crate::cli::execute(
        &runtime,
        project,
        &root.path().join("artifacts"),
        &crate::cli::CliCommand::SeatRetry {
            seat: seat.to_string(),
            task: task.to_string(),
        },
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(retry_error.contains("predates safe retry-option pinning"));
    assert!(retry_error.contains(&format!("task input {task}")));

    let inspected = crate::cli::execute(
        &runtime,
        project,
        &root.path().join("artifacts"),
        &crate::cli::CliCommand::TaskInput {
            task: task.to_string(),
            project: None,
        },
    )
    .await
    .unwrap();
    let messages: Vec<Message> = serde_json::from_value(inspected["messages"].clone()).unwrap();
    assert_eq!(messages, vec![authored]);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
