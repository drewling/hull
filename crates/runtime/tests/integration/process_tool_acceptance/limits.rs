use super::*;

#[tokio::test]
async fn bounded_process_uses_startup_snapshot_instead_of_ambient_home() {
    let root = tempfile::tempdir().unwrap();
    let expected_home = root.path().to_string_lossy().into_owned();
    fs::create_dir_all(root.path().join("project")).unwrap();
    let project = ProjectId::new();
    #[cfg(unix)]
    let (executable, args) = ("/bin/sh", vec!["-c".into(), "printf '%s' \"$HOME\"".into()]);
    #[cfg(windows)]
    let (executable, args) = fixture_command("profile", &[]);
    let registration = process_registration(
        project,
        &root.path().join("project"),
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
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":""}),
        registration,
        None,
    ))
    .await;
    generate_command(&h, RunId::new()).await.unwrap();
    assert!(
        matches!(h.provider.observed_result.lock().unwrap().as_ref(),
            Some(ToolOutcome::Success { content }) if content.iter().any(|block| matches!(block,
                hull_core::ContentBlock::Text { text } if text.contains(&expected_home)
            ))
        )
    );
    h.runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}

#[tokio::test]
async fn public_runtime_process_uses_fixed_executable_and_stdin_and_returns_output() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    fs::create_dir_all(root.path().join("project")).unwrap();
    #[cfg(unix)]
    let (executable, args) = ("/bin/cat", Vec::new());
    #[cfg(windows)]
    let (executable, args) = fixture_command("echo", &[]);
    let registration = process_registration(
        project,
        &root.path().join("project"),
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
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":"plain stdin; not a command"}),
        registration,
        None,
    ))
    .await;
    generate_command(&h, RunId::new()).await.unwrap();
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 2);
    assert!(matches!(
        h.provider.observed_result.lock().unwrap().as_ref(),
        Some(ToolOutcome::Success { content }) if content.iter().any(|block| matches!(
            block,
            hull_core::ContentBlock::Text { text } if text.contains("plain stdin; not a command")
        ))
    ));
}
