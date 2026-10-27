use super::*;

#[cfg(unix)]
#[tokio::test]
async fn public_bounded_process_uses_fixed_command_and_returns_bounded_output() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let registration = ToolRegistration::bounded_process(
        project,
        root.path(),
        "stdin_echo",
        "/bin/cat",
        Vec::new(),
        ProcessLimits {
            timeout: std::time::Duration::from_secs(2),
            max_input_bytes: 128,
            max_output_bytes: 256,
        },
    )
    .unwrap();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_result.clone(),
            arguments: serde_json::json!({"input": "hello from stdin"}),
            fragment: r#"{"input":"hello from stdin"}"#.into(),
        }),
        vec![registration],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "run the authorized command",
            Some(64),
        ))
        .await
        .unwrap();
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_result.load(Ordering::SeqCst));
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|envelope| matches!(
            &envelope.event,
            hull_core::DomainEvent::EffectSettled {
                outcome: ToolOutcome::Success { content },
                ..
            } if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("hello from stdin")))
        )));
}

#[cfg(unix)]
#[tokio::test]
async fn public_bounded_process_rejects_output_over_limit() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let registration = ToolRegistration::bounded_process(
        project,
        root.path(),
        "fixed_output",
        "/usr/bin/printf",
        vec!["%s".into(), "x".repeat(256)],
        ProcessLimits {
            timeout: std::time::Duration::from_secs(2),
            max_input_bytes: 128,
            max_output_bytes: 128,
        },
    )
    .unwrap();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            saw_tool_result: Arc::new(AtomicBool::new(false)),
            arguments: serde_json::json!({"input": "ignored by fixed command"}),
            fragment: r#"{"input":"ignored by fixed command"}"#.into(),
        }),
        vec![registration],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let run = RunId::new();
    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "run fixed output",
            Some(64),
        ))
        .await
        .unwrap();
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|envelope| matches!(
        &envelope.event,
        hull_core::DomainEvent::EffectSettled {
            outcome: ToolOutcome::Error { code, .. },
            ..
        } if code == "process_output_limit"
    )));
}

#[cfg(unix)]
#[tokio::test]
async fn public_bounded_process_deadline_covers_pipes_held_by_detached_descendant() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let child_pid = root.path().join("detached-child.pid");
    let _child_cleanup = DetachedChildCleanup(child_pid.clone());
    let script = "import os,sys,time\nready_read,ready_write=os.pipe()\npid=os.fork()\nif pid==0:\n os.close(ready_read)\n os.setsid()\n with open(sys.argv[1],'w') as pid_file: pid_file.write(str(os.getpid()))\n os.write(ready_write,b'1')\n os.close(ready_write)\n time.sleep(30)\n os._exit(0)\nos.close(ready_write)\nready=os.read(ready_read,1)\nos.close(ready_read)\nif ready!=b'1': os._exit(3)\nos._exit(0)\n";
    let registration = ToolRegistration::bounded_process(
        project,
        root.path(),
        "detached_pipe_holder",
        "/usr/bin/python3",
        vec![
            "-c".into(),
            script.into(),
            child_pid.to_string_lossy().into_owned(),
        ],
        ProcessLimits {
            timeout: std::time::Duration::from_millis(200),
            max_input_bytes: 128,
            max_output_bytes: 128,
        },
    )
    .unwrap();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            saw_tool_result: Arc::new(AtomicBool::new(false)),
            arguments: serde_json::json!({"input": "detached descendant"}),
            fragment: r#"{"input":"detached descendant"}"#.into(),
        }),
        vec![registration],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let started = tokio::time::Instant::now();
    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "run process with detached descendant",
            Some(64),
        ))
        .await;
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "the configured process deadline must also bound output pipe draining"
    );
    assert!(
        matches!(&result, Err(RuntimeError::EffectOutcomeUncertain)),
        "unexpected bounded-process result: {result:?}"
    );
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::EffectSettled {
            outcome: ToolOutcome::Unknown { .. },
            ..
        }
    )));
}

#[cfg(unix)]
#[tokio::test]
async fn public_bounded_process_timeout_is_uncertain_and_returns_promptly() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let registration = ToolRegistration::bounded_process(
        project,
        root.path(),
        "bounded_sleep",
        "/bin/sleep",
        vec!["10".into()],
        ProcessLimits {
            timeout: std::time::Duration::from_millis(100),
            max_input_bytes: 128,
            max_output_bytes: 128,
        },
    )
    .unwrap();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            saw_tool_result: Arc::new(AtomicBool::new(false)),
            arguments: serde_json::json!({"input": "bounded input"}),
            fragment: r#"{"input":"bounded input"}"#.into(),
        }),
        vec![registration],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let run = RunId::new();
    let started = tokio::time::Instant::now();
    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "run bounded sleep",
            Some(64),
        ))
        .await;
    assert!(matches!(result, Err(RuntimeError::EffectOutcomeUncertain)));
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::EffectSettled {
            outcome: ToolOutcome::Unknown { .. },
            ..
        }
    )));
}

#[test]
fn bounded_process_registration_rejects_unbounded_limits() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        ToolRegistration::bounded_process(
            ProjectId::new(),
            root.path(),
            "bounded",
            "/bin/cat",
            Vec::new(),
            ProcessLimits {
                timeout: std::time::Duration::from_secs(31),
                max_input_bytes: 128,
                max_output_bytes: 256,
            },
        )
        .is_err()
    );
}
