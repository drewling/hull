use super::*;

#[tokio::test]
async fn public_cancel_kills_started_process_and_persists_unknown_effect() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let marker = root.path().join("child-started");
    let grandchild_pid_path = root.path().join("cancel-grandchild.pid");
    let executable = std::env::current_exe().unwrap();
    let readiness = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let child_args = child_checkpoint_args(
        &marker,
        &grandchild_pid_path,
        readiness.local_addr().unwrap(),
    );
    let timeout = Duration::from_secs(10);
    let h = Box::pin(harness(root, project, executable, child_args, timeout, "")).await;
    let cleanup = DetachedChildCleanup(grandchild_pid_path.clone());
    let run = RunId::new();
    let generation_command = generate_command(&h, run);
    let generate = tokio::spawn(generation_command);

    wait_for_checkpoint(&readiness).await;
    let cancel_started = Instant::now();
    h.runtime.cancel(run).await.unwrap();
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
    assert_eq!(h.provider.request_count(), 1);
    let record = h
        .runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .expect("the cancelled run remains readable");
    assert_eq!(record.state, hull_core::RunState::Cancelled);
    drop(cleanup);
}
