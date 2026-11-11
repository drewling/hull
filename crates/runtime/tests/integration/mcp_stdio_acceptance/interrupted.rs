use super::*;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One public disconnect/reopen acceptance journey keeps dispatch, no-replay, and fresh-work assertions together."
)]
async fn runtime_disconnect_after_server_receipt_never_replays_and_allows_fresh_work() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let call_log = root.path().join("http-calls.jsonl");
    let (mut child, endpoint) = start_http_fixture(root.path(), &call_log).await;
    let project = ProjectId::new();
    let registration = McpServerRegistration::streamable_http(
        project,
        "fixture",
        auth_hash(b"qa credential rev disconnect"),
        endpoint,
        hull_mcp::HttpHeaders::default(),
    );
    let store_path = root.path().join("store.sqlite");
    let artifacts = root.path().join("artifacts");
    let store = Store::open(&store_path).unwrap();
    let store_observer = store.clone();
    let provider = mcp_provider("stall");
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
    let message_id = MessageId::new();
    let command = move |runtime: Runtime| async move {
        runtime
            .generate(
                command_id,
                owner,
                hull_runtime::SeatMessageExecution {
                    run: run_id,
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route: RouteId::from(ROUTE),
                    route_source: SourceRevision::new(
                        ProjectRelativePath::new("routes/qa.toml").unwrap(),
                        ContentHash::sha256(b"f5a3 route revision"),
                    ),
                    max_output_tokens: Some(64),
                },
                vec![Message::new(
                    message_id,
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "call the discovered echo tool".into(),
                    }],
                )],
                None,
            )
            .await
    };
    let call = tokio::spawn({
        let runtime = runtime.clone();
        async move { command(runtime).await }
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
    let _ = result;
    assert_eq!(call_log_lines(&call_log), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store_observer);

    let reopened_store = Store::open(&store_path).unwrap();
    let fresh_provider = idle_mcp_provider();
    let (fresh_route, fresh_registration, _) = route_and_provider(fresh_provider.clone());
    let reopened = Runtime::new(
        reopened_store,
        artifacts,
        vec![fresh_route],
        vec![fresh_registration],
    )
    .unwrap();
    let (fresh_task, fresh_owner) = create_task_for_project(&reopened, project).await;
    generate_command(&reopened, project, fresh_task, fresh_owner)
        .await
        .expect("new work should start while the prior MCP outcome remains unknown");
    assert_eq!(
        fresh_provider.request_count(),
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
    reason = "One public cancellation/reopen acceptance journey keeps server receipt, cancellation, and no-replay assertions together."
)]
async fn runtime_cancel_after_mcp_receipt_cancels_the_run_without_replay() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let call_log = root.path().join("http-calls.jsonl");
    let (mut child, endpoint) = start_http_fixture(root.path(), &call_log).await;
    let project = ProjectId::new();
    let registration = McpServerRegistration::streamable_http(
        project,
        "fixture",
        auth_hash(b"qa credential rev cancel"),
        endpoint,
        hull_mcp::HttpHeaders::default(),
    );
    let store_path = root.path().join("store.sqlite");
    let artifacts = root.path().join("artifacts");
    let store = Store::open(&store_path).unwrap();
    let store_observer = store.clone();
    let provider = mcp_provider("stall");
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
    let message_id = MessageId::new();
    let make_generate = move |runtime: Runtime| async move {
        runtime
            .generate(
                command_id,
                owner,
                hull_runtime::SeatMessageExecution {
                    run: run_id,
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route: RouteId::from(ROUTE),
                    route_source: SourceRevision::new(
                        ProjectRelativePath::new("routes/qa.toml").unwrap(),
                        ContentHash::sha256(b"f5a3 route revision"),
                    ),
                    max_output_tokens: Some(64),
                },
                vec![Message::new(
                    message_id,
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "call the discovered echo tool".into(),
                    }],
                )],
                None,
            )
            .await
    };
    let generation = tokio::spawn({
        let runtime = runtime.clone();
        async move { make_generate(runtime).await }
    });
    tokio::time::timeout(Duration::from_secs(60), async {
        while call_log_lines(&call_log) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture must record tools/call before cancellation");

    runtime
        .cancel(CommandId::new(), run_id)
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

    assert_eq!(
        call_log_lines(&call_log),
        1,
        "fixture received one tools/call"
    );

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store_observer);
    child.kill().await.unwrap();
    let _ = child.wait().await;
}
