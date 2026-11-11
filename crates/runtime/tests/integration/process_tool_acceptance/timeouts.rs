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
    let result = h.runtime.submit(generate_command(&h, RunId::new())).await;
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "timeout must terminate promptly"
    );
    assert!(
        result.is_ok(),
        "a timeout is returned to the model as a tool result"
    );
    assert!(matches!(
        h.provider.observed_result.lock().unwrap().as_ref(),
        Some(ToolOutcome::Error { code, .. }) if code == "process_timeout"
    ));
}

#[tokio::test]
async fn public_runtime_timeout_kills_same_group_grandchild_and_reports_an_error() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let marker = root.path().join("timeout-child-started");
    let checkpoint = tokio::net::UnixDatagram::bind(marker.with_extension("sock")).unwrap();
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
        let command = generate_command(&h, RunId::new());
        async move { runtime.submit(command).await }
    });
    wait_for_checkpoint(&checkpoint).await;
    let result = tokio::time::timeout(Duration::from_secs(30), generation)
        .await
        .expect("timeout should terminate the whole process group promptly")
        .unwrap();
    assert!(
        result.is_ok(),
        "a timeout is returned to the model as a tool result"
    );
    assert!(matches!(
        h.provider.observed_result.lock().unwrap().as_ref(),
        Some(ToolOutcome::Error { code, .. }) if code == "process_timeout"
    ));
    assert!(started.elapsed() < Duration::from_secs(30));
    let grandchild_pid: u32 = fs::read_to_string(&grandchild_pid_path)
        .unwrap()
        .parse()
        .unwrap();
    wait_for_process_exit(grandchild_pid).await;
    drop(cleanup);
}

#[tokio::test]
async fn public_runtime_process_drain_deadline_reports_detached_descendant_as_an_error() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let child_pid_path = root.path().join("detached-child.pid");
    let checkpoint = tokio::net::UnixDatagram::bind(root.path().join("detached.sock")).unwrap();
    let python = if std::path::Path::new("/usr/bin/python3").is_file() {
        "/usr/bin/python3"
    } else {
        "/opt/homebrew/bin/python3"
    };
    let script = concat!(
        "import os, socket, sys, time\n",
        "ready_read, ready_write = os.pipe()\n",
        "pid = os.fork()\n",
        "if pid == 0:\n",
        "    os.close(ready_read)\n",
        "    os.setsid()\n",
        "    with open(sys.argv[1], 'w') as marker:\n",
        "        marker.write(str(os.getpid()))\n",
        "    sock = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)\n",
        "    sock.sendto(b'ready', sys.argv[2])\n",
        "    sock.close()\n",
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
            root.path()
                .join("detached.sock")
                .to_string_lossy()
                .into_owned(),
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
        let command = generate_command(&h, run);
        async move { runtime.submit(command).await }
    });
    wait_for_checkpoint(&checkpoint).await;
    let result = tokio::time::timeout(Duration::from_secs(20), generation)
        .await
        .expect("drain deadline must not wait for detached descendant to exit")
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(
        result.is_ok(),
        "unfinished descendant pipes are returned as a tool result"
    );
    assert!(matches!(
        h.provider.observed_result.lock().unwrap().as_ref(),
        Some(ToolOutcome::Error { .. })
    ));
    drop(cleanup);
}
