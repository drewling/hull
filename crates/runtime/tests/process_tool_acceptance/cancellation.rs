use super::*;

#[tokio::test]
async fn public_cancel_kills_started_process_and_persists_unknown_effect() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let marker = root.path().join("child-started");
    let grandchild_pid_path = root.path().join("cancel-grandchild.pid");
    fs::create_dir_all(root.path().join("project")).unwrap();
    let executable = std::env::current_exe().unwrap();
    let child_args = child_checkpoint_args(&marker, &grandchild_pid_path);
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
    let cleanup = DetachedChildCleanup(grandchild_pid_path.clone());
    let run = RunId::new();
    let attempt = AttemptId::new();
    let runtime = h.runtime.clone();
    let generation_command = generate_command(&h, run, attempt);
    let generate = tokio::spawn(async move { runtime.submit(generation_command).await });

    wait_for_checkpoint(&marker, &grandchild_pid_path).await;
    let cancel_started = Instant::now();
    h.runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap();
    assert!(cancel_started.elapsed() < Duration::from_secs(30));
    let _generate_result = tokio::time::timeout(Duration::from_secs(30), generate)
        .await
        .expect("generation must finish after process cancellation")
        .unwrap();
    let child_pid: i32 = fs::read_to_string(&marker).unwrap().parse().unwrap();
    let child_still_exists = std::process::Command::new("/bin/kill")
        .args(["-0", &child_pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(
        !child_still_exists,
        "cancel must reap the launched child process"
    );
    let grandchild_pid: u32 = fs::read_to_string(&grandchild_pid_path)
        .unwrap()
        .parse()
        .unwrap();
    wait_for_process_exit(grandchild_pid).await;
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 1);
    let events = h
        .runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::EffectSettled {
            outcome: ToolOutcome::Unknown { .. },
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::RunTransitioned {
            state: hull_core::RunState::Cancelled,
            ..
        }
    )));
    drop(cleanup);
}

#[tokio::test]
async fn public_cancel_before_provider_tool_proposal_prevents_effect_intent_and_process_launch() {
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
    let generation_command = generate_command(&h, run, AttemptId::new());
    let runtime = h.runtime.clone();
    let generate = tokio::spawn(async move { runtime.submit(generation_command).await });

    tokio::time::timeout(Duration::from_secs(30), gate.started.notified())
        .await
        .expect("provider must reach the gated proposal boundary");
    h.runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap();
    let generate_result = tokio::time::timeout(Duration::from_secs(30), generate)
        .await
        .expect("generation should finish after cancellation")
        .unwrap();
    assert!(generate_result.is_err());
    assert!(
        !side_effect.exists(),
        "cancelled proposal must not launch the process"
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
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 1);
}
