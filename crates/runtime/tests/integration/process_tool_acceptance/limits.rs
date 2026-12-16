use super::*;

#[tokio::test]
async fn bounded_process_uses_startup_snapshot_instead_of_ambient_home() {
    let root = tempfile::tempdir().unwrap();
    let expected_home = root.path().to_string_lossy().into_owned();
    fs::create_dir_all(root.path().join("project")).unwrap();
    let project = ProjectId::new();
    let registration = process_registration(
        project,
        &root.path().join("project"),
        "qa.process",
        "/bin/sh",
        vec!["-c".into(), "printf '%s' \"$HOME\"".into()],
        process_limits(Duration::from_secs(3)),
    );
    let h = Box::pin(harness(root, project, registration, "", None)).await;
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
    let registration = process_registration(
        project,
        &root.path().join("project"),
        "qa.process",
        "/bin/cat",
        Vec::new(),
        process_limits(Duration::from_secs(3)),
    );
    let h = Box::pin(harness(
        root,
        project,
        registration,
        "plain stdin; not a command",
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
