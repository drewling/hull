use super::*;

async fn stopped_decision(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
) -> InterruptedRunDecisionLink {
    let task = TaskId::new();
    create_project_and_task(runtime, project, seat, task).await;
    let run = RunId::new();
    let attempt = AttemptId::new();
    let holder = format!("hull-runtime:{run}");
    let lease = runtime
        .acquire_owner(
            project,
            seat,
            holder.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .await
        .unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let scope = Scope::new(project, None, None).unwrap();
    let context = RunContext::new(run, task, scope, lease.fence, vec![source.clone()]);
    let route = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision: source,
        credential_ref: None,
    };
    let stop = crate::loop_stop::repeated_tool_failure(scope, run, attempt, seat, lease.fence);
    let decision = stop.decision.id;
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context)?;
            store.start_attempt(CommandId::new(), run, attempt, route, lease.fence)?;
            store.stop_run_with_decision(stop)?;
            Ok(())
        })
        .await
        .unwrap();
    runtime
        .release_owner(project, lease.fence, holder)
        .await
        .unwrap();
    runtime
        .interrupted_run_for_decision(project, decision)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn decision_retry_replays_after_route_removal_without_provider_redispatch() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(calls.clone()),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let pin = stopped_decision(&runtime, project, seat).await;
    let request = RetryStoppedDecision {
        command_id: CommandId::new(),
        project,
        pin,
        attempt: AttemptId::new(),
        messages: Vec::new(),
        max_output_tokens: Some(16),
        effort: None,
    };
    let first = runtime
        .retry_stopped_decision(request.clone())
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    // Reopen with no routes or providers. Exact replay must precede all provider resolution.
    let reopened = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    assert_eq!(
        reopened
            .retry_stopped_decision(request.clone())
            .await
            .unwrap(),
        first
    );
    let mut changed = request;
    changed.pin.command_id = CommandId::new();
    assert!(matches!(
        reopened.retry_stopped_decision(changed).await,
        Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cli_inbox_answer_acknowledges_a_loop_stop_decision() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let pin = stopped_decision(&runtime, project, seat).await;
    let id = serde_json::to_value(pin.decision).unwrap();
    let id = id.as_str().unwrap().to_owned();

    // The stop decision's only option shares the decision's UUID.
    let command = crate::cli::CliCommand::InboxAnswer {
        decision: id.clone(),
        option: id,
        response: Some("reviewed".into()),
    };
    let answered = crate::cli::execute(&runtime, project, root.path(), &command)
        .await
        .unwrap();
    assert_eq!(answered["answered"], true);

    let inbox = crate::cli::execute(
        &runtime,
        project,
        root.path(),
        &crate::cli::CliCommand::Inbox,
    )
    .await
    .unwrap();
    assert_eq!(inbox["decisions"], serde_json::json!([]));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
