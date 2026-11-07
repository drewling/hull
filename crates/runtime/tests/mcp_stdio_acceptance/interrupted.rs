use super::*;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One public disconnect/reopen acceptance journey keeps dispatch, durable Unknown, and no-replay assertions together."
)]
async fn runtime_disconnect_after_server_receipt_is_unknown_and_not_replayed_after_reopen() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let call_log = root.path().join("http-calls.jsonl");
    let (mut child, endpoint) = start_http_fixture(root.path(), &call_log).await;
    let project = ProjectId::new();
    let registration = McpServerRegistration::streamable_http(
        project,
        &project_root,
        endpoint,
        None,
        auth_hash(b"qa credential ref disconnect"),
        auth_hash(b"qa credential rev disconnect"),
        auth_hash(b"qa auth disconnect"),
    )
    .unwrap();
    let store_path = root.path().join("store.sqlite");
    let artifacts = root.path().join("artifacts");
    let store = Store::open(&store_path).unwrap();
    let store_observer = store.clone();
    let observation = Arc::new(Mutex::new(None));
    let provider = Arc::new(McpProvider {
        requests: AtomicUsize::new(0),
        observation,
        observed_schemas: Arc::new(Mutex::new(Vec::new())),
        call_text: "stall".into(),
        propose_call: true,
    });
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::new_with_mcp_servers(
        store,
        &artifacts,
        vec![route],
        vec![provider_registration],
        vec![],
        vec![registration],
    )
    .await
    .unwrap();
    let (task, owner) = create_project_and_task(&runtime, project).await;
    let command_id = CommandId::new();
    let run_id = RunId::new();
    let attempt_id = AttemptId::new();
    let message_id = MessageId::new();
    let command = move || RuntimeCommand::Generate {
        command_id,
        run: run_id,
        attempt: attempt_id,
        task,
        scope: Scope::new(project, None, None).unwrap(),
        owner,
        route: RouteId::from(ROUTE),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/qa.toml").unwrap(),
            ContentHash::sha256(b"f5a3 route revision"),
        ),
        messages: vec![Message::new(
            message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: "call the discovered echo tool".into(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(64),
    };
    let call = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.submit(command()).await }
    });
    tokio::time::timeout(Duration::from_secs(60), async {
        while call_log_lines(&call_log) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture must record tools/call before disconnect");
    child.kill().await.unwrap();
    let _ = child.wait().await;
    let result = tokio::time::timeout(Duration::from_secs(60), call)
        .await
        .unwrap()
        .unwrap();
    assert!(
        result.is_err(),
        "lost response must not be reported as successful generation"
    );
    let events = store_observer
        .events_after(project, hull_core::EventCursor::ZERO, 10_000)
        .unwrap()
        .events;
    assert!(
        events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::EffectSettled {
                outcome: ToolOutcome::Unknown { .. },
                ..
            }
        )),
        "disconnect after server receipt must persist Unknown settlement"
    );
    assert_eq!(call_log_lines(&call_log), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store_observer);

    let reopened_store = Store::open(&store_path).unwrap();
    let reopened_store_observer = reopened_store.clone();
    let fresh_provider = Arc::new(McpProvider {
        requests: AtomicUsize::new(0),
        observation: Arc::new(Mutex::new(None)),
        observed_schemas: Arc::new(Mutex::new(Vec::new())),
        call_text: "no call".into(),
        propose_call: false,
    });
    let (fresh_route, fresh_registration, _) = route_and_provider(fresh_provider.clone());
    let reopened = Runtime::new(
        reopened_store,
        artifacts,
        vec![fresh_route],
        vec![fresh_registration],
    )
    .unwrap();
    let recovery = reopened_store_observer
        .startup_recovery_snapshot(project)
        .unwrap();
    assert!(
        !reopened_store_observer
            .project_has_recovery_blockers(project)
            .unwrap(),
        "terminal unknown outcome should not block the reopened project: {recovery:?}"
    );
    let replay = reopened.submit(command()).await;
    assert!(
        matches!(replay, Err(RuntimeError::PreviousRunUncertain)),
        "uncertain run should replay as PreviousRunUncertain, never a fresh provider/tool call"
    );
    assert_eq!(
        provider.requests.load(Ordering::SeqCst),
        1,
        "replay must not call provider again"
    );
    assert_eq!(
        call_log_lines(&call_log),
        1,
        "replay must not invoke server again"
    );
    let (fresh_task, fresh_owner) = create_task_for_project(&reopened, project).await;
    reopened
        .submit(generate_command(project, fresh_task, fresh_owner))
        .await
        .expect("new work should start while the prior MCP outcome remains unknown");
    assert_eq!(
        fresh_provider.requests.load(Ordering::SeqCst),
        1,
        "fresh work should reach its provider"
    );
    assert_eq!(
        call_log_lines(&call_log),
        1,
        "fresh work must not replay the original MCP effect"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One public cancellation/reopen acceptance journey keeps server receipt, cancellation, durable Unknown, and no-replay assertions together."
)]
async fn runtime_cancel_after_mcp_receipt_persists_unknown_and_prevents_replay() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let call_log = root.path().join("http-calls.jsonl");
    let (mut child, endpoint) = start_http_fixture(root.path(), &call_log).await;
    let project = ProjectId::new();
    let registration = McpServerRegistration::streamable_http(
        project,
        &project_root,
        endpoint,
        None,
        auth_hash(b"qa credential ref cancel"),
        auth_hash(b"qa credential rev cancel"),
        auth_hash(b"qa auth cancel"),
    )
    .unwrap();
    let store_path = root.path().join("store.sqlite");
    let artifacts = root.path().join("artifacts");
    let store = Store::open(&store_path).unwrap();
    let store_observer = store.clone();
    let provider = Arc::new(McpProvider {
        requests: AtomicUsize::new(0),
        observation: Arc::new(Mutex::new(None)),
        observed_schemas: Arc::new(Mutex::new(Vec::new())),
        call_text: "stall".into(),
        propose_call: true,
    });
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::new_with_mcp_servers(
        store,
        &artifacts,
        vec![route],
        vec![provider_registration],
        vec![],
        vec![registration],
    )
    .await
    .unwrap();
    let (task, owner) = create_project_and_task(&runtime, project).await;
    let command_id = CommandId::new();
    let run_id = RunId::new();
    let attempt_id = AttemptId::new();
    let message_id = MessageId::new();
    let make_generate = move || RuntimeCommand::Generate {
        command_id,
        run: run_id,
        attempt: attempt_id,
        task,
        scope: Scope::new(project, None, None).unwrap(),
        owner,
        route: RouteId::from(ROUTE),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/qa.toml").unwrap(),
            ContentHash::sha256(b"f5a3 route revision"),
        ),
        messages: vec![Message::new(
            message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: "call the discovered echo tool".into(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(64),
    };
    let generation = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.submit(make_generate()).await }
    });
    tokio::time::timeout(Duration::from_secs(60), async {
        while call_log_lines(&call_log) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture must record tools/call before cancellation");

    runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run: run_id,
        })
        .await
        .expect("cancellation should persist before signalling the active call");
    let generation_result = tokio::time::timeout(Duration::from_secs(60), generation)
        .await
        .expect("cancelled Generate should finish promptly")
        .unwrap();
    assert!(
        matches!(
            generation_result,
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        ),
        "public Generate should report cancellation, got {generation_result:?}"
    );

    let events = store_observer
        .events_after(project, hull_core::EventCursor::ZERO, 10_000)
        .unwrap()
        .events;
    assert!(
        events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::EffectSettled {
                outcome: ToolOutcome::Unknown { .. },
                ..
            }
        )),
        "post-dispatch cancellation must persist Unknown settlement"
    );
    assert_eq!(
        call_log_lines(&call_log),
        1,
        "fixture received one tools/call"
    );

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store_observer);
    let reopened =
        Runtime::new(Store::open(&store_path).unwrap(), artifacts, vec![], vec![]).unwrap();
    let replay = reopened.submit(make_generate()).await;
    assert!(
        matches!(
            replay,
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        ),
        "replay of the cancelled command must remain cancelled, got {replay:?}"
    );
    assert_eq!(
        provider.requests.load(Ordering::SeqCst),
        1,
        "cancelled replay must not call provider again"
    );
    assert_eq!(
        call_log_lines(&call_log),
        1,
        "cancelled replay must not invoke MCP server again"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    child.kill().await.unwrap();
    let _ = child.wait().await;
}
