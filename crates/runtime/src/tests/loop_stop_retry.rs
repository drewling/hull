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
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let scope = Scope::new(project, None, None).unwrap();
    let context = RunContext::new(run, task, scope, seat, vec![source.clone()]);
    let route = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision: source,
        credential_ref: None,
    };
    let stop = crate::loop_stop::max_turns(scope, run, attempt, seat);
    let decision = stop.decision.id;
    runtime
        .store_call(move |store| {
            store.begin_run(context)?;
            store.start_attempt(run, attempt, route, None)?;
            store.stop_run_with_decision(stop)?;
            Ok(())
        })
        .await
        .unwrap();
    runtime
        .interrupted_run_for_decision(project, decision)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn cli_inbox_answer_acknowledges_a_turn_limit_stop() {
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
