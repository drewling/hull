use super::*;

#[tokio::test]
async fn public_runtime_process_timeout_is_unknown_and_returns_promptly() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    fs::create_dir_all(root.path().join("project")).unwrap();
    let registration = process_registration(
        project,
        &root.path().join("project"),
        "qa.process",
        "/bin/sleep",
        vec!["10".into()],
        ProcessLimits {
            timeout: Duration::from_millis(150),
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
    let started = Instant::now();
    let result = h
        .runtime
        .submit(generate_command(&h, RunId::new(), AttemptId::new()))
        .await;
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "timeout must terminate promptly"
    );
    assert!(
        matches!(result, Err(RuntimeError::EffectOutcomeUncertain)),
        "an uncertain timed-out effect must not be reported as successful generation"
    );
    let events = h
        .runtime
        .events_after(h.project, EventCursor::ZERO)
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
}

#[tokio::test]
async fn public_runtime_timeout_kills_same_group_grandchild_and_persists_unknown() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let marker = root.path().join("timeout-child-started");
    let grandchild_pid_path = root.path().join("timeout-grandchild.pid");
    let executable = std::env::current_exe().unwrap();
    let child_args = child_checkpoint_args(&marker, &grandchild_pid_path);
    let registration = process_registration(
        project,
        &project_root,
        "qa.process",
        executable,
        child_args,
        ProcessLimits {
            timeout: Duration::from_secs(4),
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
    let started = Instant::now();
    let generation = tokio::spawn({
        let runtime = h.runtime.clone();
        let command = generate_command(&h, RunId::new(), AttemptId::new());
        async move { runtime.submit(command).await }
    });
    wait_for_checkpoint(&marker, &grandchild_pid_path).await;
    let result = tokio::time::timeout(Duration::from_secs(30), generation)
        .await
        .expect("timeout should terminate the whole process group promptly")
        .unwrap();
    assert!(result.is_err(), "timed-out effect must not return success");
    assert!(started.elapsed() < Duration::from_secs(30));
    let grandchild_pid: u32 = fs::read_to_string(&grandchild_pid_path)
        .unwrap()
        .parse()
        .unwrap();
    wait_for_process_exit(grandchild_pid).await;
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
    drop(cleanup);
}

#[tokio::test]
async fn public_runtime_process_drain_deadline_marks_detached_descendant_unknown() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let child_pid_path = root.path().join("detached-child.pid");
    let python = if std::path::Path::new("/usr/bin/python3").is_file() {
        "/usr/bin/python3"
    } else {
        "/opt/homebrew/bin/python3"
    };
    let script = concat!(
        "import os, sys, time\n",
        "ready_read, ready_write = os.pipe()\n",
        "pid = os.fork()\n",
        "if pid == 0:\n",
        "    os.close(ready_read)\n",
        "    os.setsid()\n",
        "    with open(sys.argv[1], 'w') as marker:\n",
        "        marker.write(str(os.getpid()))\n",
        "    os.write(ready_write, b'1')\n",
        "    os.close(ready_write)\n",
        "    time.sleep(30)\n",
        "    os._exit(0)\n",
        "os.close(ready_write)\n",
        "ready = os.read(ready_read, 1)\n",
        "os.close(ready_read)\n",
        "if ready != b'1': os._exit(3)\n",
        "os._exit(0)\n"
    );
    let registration = process_registration(
        project,
        &project_root,
        "qa.process",
        python,
        vec![
            "-c".into(),
            script.into(),
            child_pid_path.to_string_lossy().into_owned(),
        ],
        ProcessLimits {
            // The deadline includes process startup. Leave scheduler contention room so the
            // child can fork and record its pid before the drain deadline is exercised.
            timeout: Duration::from_secs(2),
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
    let cleanup = DetachedChildCleanup(child_pid_path.clone());
    let run = RunId::new();
    let started = Instant::now();
    let generation = tokio::spawn({
        let runtime = h.runtime.clone();
        let command = generate_command(&h, run, AttemptId::new());
        async move { runtime.submit(command).await }
    });
    tokio::time::timeout(Duration::from_secs(20), async {
        while !child_pid_path.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("setsid descendant should start and record its pid");
    let result = tokio::time::timeout(Duration::from_secs(20), generation)
        .await
        .expect("drain deadline must not wait for detached descendant to exit")
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(
        matches!(result, Err(RuntimeError::EffectOutcomeUncertain)),
        "unfinished descendant pipes must not be a success"
    );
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
    drop(cleanup);
}
