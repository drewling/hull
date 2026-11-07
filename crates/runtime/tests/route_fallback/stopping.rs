use super::*;

#[tokio::test]
async fn public_runtime_does_not_fallback_after_authentication_failure() {
    let root = tempfile::tempdir().unwrap();
    let primary = Arc::new(AuthenticationFailureProvider {
        calls: AtomicUsize::new(0),
    });
    let secondary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: false,
        rate_limited: false,
    });
    let (runtime, project, task, owner) = setup_runtime(
        &root,
        primary.clone(),
        secondary.clone(),
        route("secondary-route", "secondary-provider", "secondary-model"),
    )
    .await;
    let run = RunId::new();
    let result = runtime
        .submit(generate_routes_command(GenerationIds {
            command_id: CommandId::new(),
            project,
            task,
            owner,
            run,
            attempts: [AttemptId::new(), AttemptId::new()],
            message_id: MessageId::new(),
        }))
        .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::Authentication))
    ));
    assert_eq!(primary.calls.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.calls.load(Ordering::SeqCst), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn public_runtime_does_not_fallback_after_committing_a_tool_effect() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let task = TaskId::new();
    let owner = SeatId::new();
    let primary = Arc::new(ToolThenTransientProvider {
        calls: AtomicUsize::new(0),
    });
    let secondary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: false,
        rate_limited: false,
    });
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![
            tool_route("primary-route", "primary-provider", "primary-model"),
            tool_route("secondary-route", "secondary-provider", "secondary-model"),
        ],
        vec![
            ProviderRegistration {
                id: ProviderId::from("primary-provider"),
                name: "primary".to_owned(),
                adapter: primary.clone(),
            },
            ProviderRegistration {
                id: ProviderId::from("secondary-provider"),
                name: "secondary".to_owned(),
                adapter: secondary.clone(),
            },
        ],
        vec![hull_runtime::ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Committed effect project".to_owned(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "Effect owner".to_owned(),
            role: "implementer".to_owned(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Do not replay a committed tool effect".to_owned(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await
        .unwrap();
    let result = runtime
        .submit(generate_routes_command(GenerationIds {
            command_id: CommandId::new(),
            project,
            task,
            owner,
            run: RunId::new(),
            attempts: [AttemptId::new(), AttemptId::new()],
            message_id: MessageId::new(),
        }))
        .await;
    assert!(
        matches!(
            result,
            Err(RuntimeError::Provider(ProviderError::Transient))
        ),
        "expected the primary provider's transient error, got {result:?}"
    );
    assert_eq!(primary.calls.load(Ordering::SeqCst), 2);
    assert_eq!(secondary.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        fs::read_to_string(project_root.join("notes/fallback.txt")).unwrap(),
        "primary effect committed"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn public_runtime_cancellation_prevents_the_next_fallback_route() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let project = ProjectId::new();
    let task = TaskId::new();
    let owner = SeatId::new();
    let primary = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: true,
        rate_limited: false,
    });
    let second_started = Arc::new(Notify::new());
    let second = Arc::new(WaitingProvider {
        calls: AtomicUsize::new(0),
        started: second_started.clone(),
    });
    let third = Arc::new(FallbackProvider {
        calls: AtomicUsize::new(0),
        failure: false,
        rate_limited: false,
    });
    let runtime = Runtime::new(
        store,
        root.path().join("artifacts"),
        vec![
            route("primary-route", "primary-provider", "primary-model"),
            route("secondary-route", "secondary-provider", "secondary-model"),
            route("tertiary-route", "tertiary-provider", "tertiary-model"),
        ],
        vec![
            ProviderRegistration {
                id: ProviderId::from("primary-provider"),
                name: "primary".to_owned(),
                adapter: primary.clone(),
            },
            ProviderRegistration {
                id: ProviderId::from("secondary-provider"),
                name: "secondary".to_owned(),
                adapter: second.clone(),
            },
            ProviderRegistration {
                id: ProviderId::from("tertiary-provider"),
                name: "tertiary".to_owned(),
                adapter: third.clone(),
            },
        ],
    )
    .unwrap();
    create_project_and_task(
        &runtime,
        project,
        task,
        owner,
        "Fallback cancellation project",
        "Cancel before the final fallback",
    )
    .await;
    let run = RunId::new();
    let mut command = generate_routes_command(GenerationIds {
        command_id: CommandId::new(),
        project,
        task,
        owner,
        run,
        attempts: [AttemptId::new(), AttemptId::new()],
        message_id: MessageId::new(),
    });
    if let RuntimeCommand::GenerateRoutes { routes, .. } = &mut command {
        routes.push((AttemptId::new(), RouteId::from("tertiary-route")));
    } else {
        unreachable!("the acceptance command uses the ordered route API");
    }
    let generate_runtime = runtime.clone();
    let generate = tokio::spawn(async move { generate_runtime.submit(command).await });
    tokio::time::timeout(std::time::Duration::from_secs(2), second_started.notified())
        .await
        .expect("the second provider should begin after the primary transient error");
    runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap();
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(2), generate)
            .await
            .unwrap()
            .unwrap(),
        Err(RuntimeError::Provider(ProviderError::Cancelled))
    ));
    assert_eq!(primary.calls.load(Ordering::SeqCst), 1);
    assert_eq!(second.calls.load(Ordering::SeqCst), 1);
    assert_eq!(third.calls.load(Ordering::SeqCst), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
