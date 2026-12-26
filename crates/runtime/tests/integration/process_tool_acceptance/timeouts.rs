use super::*;

#[tokio::test]
async fn public_runtime_timeout_kills_same_group_grandchild_and_reports_an_error() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let marker = root.path().join("timeout-child-started");
    let grandchild_pid_path = root.path().join("timeout-grandchild.pid");
    let executable = std::env::current_exe().unwrap();
    let readiness = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let child_args = child_checkpoint_args(
        &marker,
        &grandchild_pid_path,
        readiness.local_addr().unwrap(),
    );
    let timeout = Duration::from_secs(4);
    let h = Box::pin(harness(root, project, executable, child_args, timeout, "")).await;
    let cleanup = DetachedChildCleanup(grandchild_pid_path.clone());
    let started = Instant::now();
    let generation = tokio::spawn(generate_command(&h, RunId::new()));
    wait_for_checkpoint(&readiness).await;
    let result = tokio::time::timeout(Duration::from_secs(30), generation)
        .await
        .expect("timeout should terminate the whole process group promptly")
        .unwrap();
    assert!(
        result.is_ok(),
        "a timeout is returned to the model as a tool result"
    );
    assert!(matches!(
        observed_result(&h),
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
    let args = vec![
        "-c".into(),
        script.into(),
        child_pid_path.to_string_lossy().into_owned(),
    ];
    let timeout = Duration::from_secs(20);
    let h = Box::pin(harness(root, project, python, args, timeout, "")).await;
    let cleanup = DetachedChildCleanup(child_pid_path.clone());
    let started = Instant::now();
    // The parent exits successfully only after the detached descendant holds the pipes.
    let result = tokio::time::timeout(Duration::from_secs(30), generate_command(&h, RunId::new()))
        .await
        .expect("drain deadline must not wait for detached descendant to exit");
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(
        result.is_ok(),
        "unfinished descendant pipes are returned as a tool result"
    );
    let Some(ToolOutcome::Error { code, message }) = observed_result(&h) else {
        panic!("detached descendant pipe drain should return an error");
    };
    assert_eq!(code, "outcome_unknown");
    assert_eq!(
        message,
        "process pipe drain exceeded the deadline; outcome unknown; it may have partly run. Inspect state before retrying."
    );
    drop(cleanup);
}
