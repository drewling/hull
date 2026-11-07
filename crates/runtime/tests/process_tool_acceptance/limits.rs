use super::*;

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
    let receipt = h
        .runtime
        .submit(generate_command(&h, RunId::new(), AttemptId::new()))
        .await
        .unwrap();
    assert!(receipt.last_cursor.is_some());
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 2);
    assert!(matches!(
        h.provider.observed_result.lock().unwrap().as_ref(),
        Some(ToolOutcome::Success { content }) if content.iter().any(|block| matches!(
            block,
            hull_core::ContentBlock::Text { text } if text.contains("plain stdin; not a command")
        ))
    ));
    let events = h
        .runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::EffectSettled { outcome: ToolOutcome::Success { content }, .. }
            if content.iter().any(|block| matches!(block, hull_core::ContentBlock::Text { text } if text.contains("plain stdin; not a command")))
    )));
}

#[tokio::test]
async fn public_runtime_process_executes_fixed_argument_above_previous_ceiling() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let argument = "x".repeat(8 * 1024 + 1);
    let registration = process_registration(
        project,
        &project_root,
        "qa.process",
        "/usr/bin/printf",
        vec!["<%.1s>".into(), argument],
        ProcessLimits {
            timeout: Duration::from_secs(3),
            max_input_bytes: 1024,
            max_output_bytes: 16 * 1024,
            max_fixed_args_bytes: 16 * 1024,
            max_fixed_args_count: 2,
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

    h.runtime
        .submit(generate_command(&h, RunId::new(), AttemptId::new()))
        .await
        .unwrap();

    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 2);
    assert!(matches!(
        h.provider.observed_result.lock().unwrap().as_ref(),
        Some(ToolOutcome::Success { content }) if content.iter().any(|block| matches!(
            block,
            hull_core::ContentBlock::Text { text } if text.contains("<x>")
        ))
    ));
}

#[tokio::test]
async fn public_runtime_process_output_limit_is_a_recorded_error() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    fs::create_dir_all(root.path().join("project")).unwrap();
    let registration = process_registration(
        project,
        &root.path().join("project"),
        "qa.process",
        "/usr/bin/printf",
        vec!["0123456789abcdef".into()],
        ProcessLimits {
            timeout: Duration::from_secs(3),
            max_input_bytes: 1024,
            max_output_bytes: 8,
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
    let result = h
        .runtime
        .submit(generate_command(&h, RunId::new(), AttemptId::new()))
        .await;
    assert!(
        result.is_ok(),
        "bounded output failure should be returned as a tool result"
    );
    assert!(matches!(
        h.provider.observed_result.lock().unwrap().as_ref(),
        Some(ToolOutcome::Error { code, .. }) if code == "process_output_limit"
    ));
    let events = h
        .runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::EffectSettled { outcome: ToolOutcome::Error { code, .. }, .. }
            if code == "process_output_limit"
    )));
}

#[tokio::test]
async fn public_runtime_process_input_limit_rejects_before_launch() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let side_effect = root.path().join("must-not-exist");
    let registration = process_registration(
        project,
        &project_root,
        "qa.process",
        "/usr/bin/touch",
        vec![side_effect.to_string_lossy().into_owned()],
        ProcessLimits {
            timeout: Duration::from_secs(3),
            max_input_bytes: 1,
            max_output_bytes: 1024,
            max_fixed_args_bytes: TEST_MAX_FIXED_ARGS_BYTES,
            max_fixed_args_count: TEST_MAX_FIXED_ARGS_COUNT,
        },
    );
    let h = Box::pin(harness(
        root,
        project,
        "qa.process",
        serde_json::json!({"input":"too long"}),
        registration,
        None,
    ))
    .await;
    let result = h
        .runtime
        .submit(generate_command(&h, RunId::new(), AttemptId::new()))
        .await;
    assert!(
        result.is_ok(),
        "task submission should return its receipt before tool dispatch validates the process input"
    );
    assert!(
        !side_effect.exists(),
        "oversized input must not start the command"
    );
    let events = h
        .runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(
        !events
            .iter()
            .any(|event| matches!(&event.event, hull_core::DomainEvent::EffectIntent { .. }))
    );
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 2);
    assert!(matches!(
        h.provider.observed_result.lock().unwrap().as_ref(),
        Some(ToolOutcome::Error { code, .. }) if code == "invalid_tool_arguments"
    ));
}
