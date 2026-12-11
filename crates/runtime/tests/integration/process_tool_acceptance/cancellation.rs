use super::*;

#[tokio::test]
async fn public_cancel_kills_started_process_and_persists_unknown_effect() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let marker = root.path().join("child-started");
    let grandchild_pid_path = root.path().join("cancel-grandchild.pid");
    fs::create_dir_all(root.path().join("project")).unwrap();
    let executable = std::env::current_exe().unwrap();
    let readiness = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let child_args = child_checkpoint_args(
        &marker,
        &grandchild_pid_path,
        readiness.local_addr().unwrap(),
    );
    let registration = process_registration(
        project,
        &root.path().join("project"),
        "qa.process",
        executable,
        child_args,
        ProcessLimits {
            timeout: Duration::from_secs(10),
            max_input_bytes: 1024,
            max_output_bytes: 1024,
            max_fixed_args_bytes: TEST_MAX_FIXED_ARGS_BYTES,
            max_fixed_args_count: TEST_MAX_FIXED_ARGS_COUNT,
        },
    );
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":""}),
        registration,
        None,
    ))
    .await;
    #[cfg(unix)]
    let cleanup = DetachedChildCleanup(grandchild_pid_path.clone());
    let run = RunId::new();
    let _attempt = AttemptId::FIRST;
    let generation_command = generate_command(&h, run);
    let generate = tokio::spawn(generation_command);

    wait_for_checkpoint(&readiness).await;
    let child = observe_process(&marker);
    let grandchild = observe_process(&grandchild_pid_path);
    let cancel_started = Instant::now();
    h.runtime.cancel(run).await.unwrap();
    assert!(cancel_started.elapsed() < Duration::from_secs(30));
    let _generate_result = tokio::time::timeout(Duration::from_secs(30), generate)
        .await
        .expect("generation must finish after process cancellation")
        .unwrap();
    wait_for_process_exit(child).await;
    wait_for_process_exit(grandchild).await;
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 1);
    let record = h
        .runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .expect("the cancelled run remains readable");
    assert_eq!(record.state, hull_core::RunState::Cancelled);
    #[cfg(unix)]
    drop(cleanup);
}

#[tokio::test]
async fn public_cancel_before_provider_tool_proposal_prevents_process_launch() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let side_effect = root.path().join("must-not-exist");
    let args = vec![side_effect.to_string_lossy().into_owned()];
    #[cfg(unix)]
    let executable = "/usr/bin/touch";
    #[cfg(windows)]
    let (executable, args) = fixture_command("mark", &args);
    let registration = process_registration(
        project,
        &project_root,
        "qa.process",
        executable,
        args,
        ProcessLimits {
            timeout: Duration::from_secs(3),
            max_input_bytes: 1024,
            max_output_bytes: 1024,
            max_fixed_args_bytes: TEST_MAX_FIXED_ARGS_BYTES,
            max_fixed_args_count: TEST_MAX_FIXED_ARGS_COUNT,
        },
    );
    let gate = Arc::new(ProviderGate::new());
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":""}),
        registration,
        Some(gate.clone()),
    ))
    .await;
    let run = RunId::new();
    let generation_command = generate_command(&h, run);
    let generate = tokio::spawn(generation_command);

    tokio::time::timeout(Duration::from_secs(30), gate.started.notified())
        .await
        .expect("provider must reach the gated proposal boundary");
    h.runtime.cancel(run).await.unwrap();
    let generate_result = tokio::time::timeout(Duration::from_secs(30), generate)
        .await
        .expect("generation should finish after cancellation")
        .unwrap();
    assert!(generate_result.is_err());
    assert!(
        !side_effect.exists(),
        "cancelled proposal must not launch the process"
    );
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 1);
}
