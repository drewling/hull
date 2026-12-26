use super::*;

/// A Runtime whose project HTTP server holds `tools/call`, with a generation that has reached it.
struct StalledCall {
    root: tempfile::TempDir,
    call_log: PathBuf,
    project: ProjectId,
    runtime: Runtime,
    server: tokio::process::Child,
    run: RunId,
    activity: hull_runtime::ToolActivitySubscription,
    generation: tokio::task::JoinHandle<Result<(), RuntimeError>>,
    _receipt: tokio::net::TcpStream,
}

async fn stalled_call() -> StalledCall {
    let root = tempfile::tempdir().unwrap();
    let call_log = root.path().join("http-calls.jsonl");
    let gate = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (server, endpoint) =
        start_http_fixture(&call_log, Some(gate.local_addr().unwrap()), &[]).await;
    let project = ProjectId::new();
    let registration = http_registration(project, endpoint);
    let runtime = mcp_runtime(root.path(), mcp_provider("stall"), vec![registration]).await;
    let (task, owner) =
        create_project_and_task_at_root(&runtime, project, root.path().join("project")).await;
    let run = RunId::new();
    let activity = runtime.prepare_tool_activity(run).unwrap();
    let generation = tokio::spawn({
        let runtime = runtime.clone();
        async move {
            runtime
                .generate(
                    owner,
                    hull_runtime::SeatMessageExecution {
                        run,
                        work: Some((Scope::of_project(project), task)),
                        max_output_tokens: Some(64),
                    },
                    RouteId::from(ROUTE),
                    vec![Message::from_text(
                        Role::User,
                        "call the discovered echo tool",
                    )],
                    None,
                )
                .await
        }
    });
    let (receipt, _) = tokio::time::timeout(Duration::from_secs(60), gate.accept())
        .await
        .expect("fixture must record tools/call before the interruption")
        .unwrap();
    StalledCall {
        root,
        call_log,
        project,
        runtime,
        server,
        run,
        activity,
        generation,
        _receipt: receipt,
    }
}

#[tokio::test]
async fn runtime_disconnect_after_server_receipt_never_replays_and_allows_fresh_work() {
    let mut call = stalled_call().await;
    call.server.kill().await.unwrap();
    let _test_result = call.server.wait().await;
    let _result = tokio::time::timeout(Duration::from_secs(60), call.generation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(call_log_lines(&call.call_log), 1);
    call.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(call.runtime);

    let fresh_provider = idle_mcp_provider();
    let (fresh_route, fresh_registration) = route_and_provider(fresh_provider.clone());
    let reopened = Runtime::open_with_providers(
        call.root.path(),
        vec![fresh_route],
        vec![fresh_registration],
    )
    .await
    .unwrap();
    let (fresh_task, fresh_owner) = create_task_for_project(&reopened, call.project).await;
    generate_command(&reopened, call.project, fresh_task, fresh_owner)
        .await
        .expect("new work should start while the prior MCP outcome remains unknown");
    assert_eq!(
        fresh_provider.request_count(),
        1,
        "fresh work should reach its provider"
    );
    assert_eq!(
        call_log_lines(&call.call_log),
        1,
        "fresh work must not replay the original MCP effect"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn runtime_cancel_after_mcp_receipt_cancels_the_run_without_replay() {
    let mut call = stalled_call().await;
    let snapshot = call.activity.snapshot();
    assert_eq!(snapshot.phase, hull_runtime::ToolActivityPhase::Active);
    assert_eq!(snapshot.active_call_count, 1);
    assert_eq!(snapshot.description, None, "dynamic MCP tools stay generic");

    call.runtime
        .cancel(call.run)
        .await
        .expect("cancellation should persist before signalling the active call");
    let generation_result = tokio::time::timeout(Duration::from_secs(60), call.generation)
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
    let snapshot = call.activity.snapshot();
    assert_eq!(snapshot.phase, hull_runtime::ToolActivityPhase::Finished);
    assert_eq!(snapshot.description, None);
    assert_eq!(
        call_log_lines(&call.call_log),
        1,
        "fixture received one tools/call"
    );

    call.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(call.runtime);
    call.server.kill().await.unwrap();
    let _test_result = call.server.wait().await;
}
