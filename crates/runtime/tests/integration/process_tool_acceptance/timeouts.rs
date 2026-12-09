use super::*;
#[cfg(unix)]
use tokio::io::AsyncReadExt;

#[tokio::test]
async fn public_runtime_process_timeout_is_unknown_and_returns_promptly() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    fs::create_dir_all(root.path().join("project")).unwrap();
    #[cfg(unix)]
    let (executable, args) = ("/bin/sleep", vec!["10".into()]);
    #[cfg(windows)]
    let (executable, args) = fixture_command("wait", &[]);
    let registration = process_registration(
        project,
        &root.path().join("project"),
        "qa.process",
        executable,
        args,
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
    let result = generate_command(&h, RunId::new()).await;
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
    let grandchild_pid_path = root.path().join("timeout-grandchild.pid");
    let executable = std::env::current_exe().unwrap();
    let readiness = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let child_args = child_checkpoint_args(
        &marker,
        &grandchild_pid_path,
        readiness.local_addr().unwrap(),
    );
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
    #[cfg(unix)]
    let cleanup = DetachedChildCleanup(grandchild_pid_path.clone());
    let started = Instant::now();
    let generation = tokio::spawn(generate_command(&h, RunId::new()));
    wait_for_checkpoint(&readiness).await;
    let child = observe_process(&marker);
    let grandchild = observe_process(&grandchild_pid_path);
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
    wait_for_process_exit(child).await;
    wait_for_process_exit(grandchild).await;
    #[cfg(unix)]
    drop(cleanup);
}

#[cfg(unix)]
#[tokio::test]
async fn public_runtime_process_drain_deadline_reports_detached_descendant_as_an_error() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let child_pid_path = root.path().join("detached-child.pid");
    let readiness = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let readiness_port = readiness.local_addr().unwrap().port();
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
        "    with socket.create_connection(('127.0.0.1', int(sys.argv[2])), timeout=10) as ready:\n",
        "        ready.sendall(b'1')\n",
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
            readiness_port.to_string(),
        ],
        ProcessLimits {
            // The deadline includes process startup; leave room for the child to fork and signal
            // readiness before the detached-descendant pipe-drain deadline is exercised.
            timeout: Duration::from_secs(20),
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
    let mut generation = tokio::spawn(generate_command(&h, run));
    let child_ready = async {
        let (mut connection, _) = tokio::time::timeout(Duration::from_secs(30), readiness.accept())
            .await
            .expect("detached descendant should signal readiness")
            .expect("readiness listener should accept the child connection");
        let mut signal = [0; 1];
        tokio::time::timeout(Duration::from_secs(30), connection.read_exact(&mut signal))
            .await
            .expect("detached descendant should send its readiness byte")
            .expect("detached descendant readiness connection should remain open");
        assert_eq!(signal, [b'1']);
    };
    tokio::select! {
        biased;
        () = child_ready => {}
        result = &mut generation => {
            let result = result.expect("process generation should not panic before readiness");
            let observed = h.provider.observed_result.lock().unwrap();
            let error_code = match observed.as_ref() {
                Some(ToolOutcome::Error { code, .. }) => Some(code.as_str()),
                _ => None,
            };
            panic!(
                "process generation ended before detached descendant readiness (generation succeeded: {}, tool error code: {error_code:?})",
                result.is_ok()
            );
        }
    }
    let result = tokio::time::timeout(Duration::from_secs(30), generation)
        .await
        .expect("drain deadline must not wait for detached descendant to exit")
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(
        result.is_ok(),
        "unfinished descendant pipes are returned as a tool result"
    );
    let observed = h.provider.observed_result.lock().unwrap();
    let Some(ToolOutcome::Error { code, message }) = observed.as_ref() else {
        panic!("detached descendant pipe drain should return an error");
    };
    assert_eq!(code, "outcome_unknown");
    assert_eq!(
        message,
        "process pipe drain exceeded the deadline; outcome unknown; it may have partly run. Inspect state before retrying."
    );
    drop(cleanup);
}
