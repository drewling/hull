use super::*;

const CHILD_ROOT: &str = "HULL_TEST_COMPACTION_CRASH_ROOT";
const CHILD_PROJECT: &str = "HULL_TEST_COMPACTION_CRASH_PROJECT";
const CHILD_SEAT: &str = "HULL_TEST_COMPACTION_CRASH_SEAT";
const CHILD_TASK: &str = "HULL_TEST_COMPACTION_CRASH_TASK";
const CHILD_RUN: &str = "HULL_TEST_COMPACTION_CRASH_RUN";

async fn run_crash_child_if_requested() {
    let Some(root) = std::env::var_os(CHILD_ROOT) else {
        return;
    };
    let project: ProjectId =
        serde_json::from_str(&std::env::var(CHILD_PROJECT).expect("child project id is supplied"))
            .unwrap();
    let seat: SeatId =
        serde_json::from_str(&std::env::var(CHILD_SEAT).expect("child seat id is supplied"))
            .unwrap();
    let task: TaskId =
        serde_json::from_str(&std::env::var(CHILD_TASK).expect("child task id is supplied"))
            .unwrap();
    let run: RunId =
        serde_json::from_str(&std::env::var(CHILD_RUN).expect("child run id is supplied")).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let (runtime, _tool_calls, _count_mode) = compaction_runtime_with_tool(
        Path::new(&root),
        calls,
        Arc::new(Mutex::new(Vec::new())),
        None,
        None,
        false,
    );
    // Exit without unwinding immediately after publication, before Store admission.
    *runtime.inner.checkpoint_after_write_hook.lock().unwrap() =
        Some(Box::new(|| std::process::exit(86)));

    let _ = generate_with_compaction_fixture_for_run(&runtime, project, seat, task, run).await;
    panic!("child generation returned without reaching the post-write crash point");
}

fn assert_child_crashed_after_checkpoint_write(
    root: &Path,
    project: &ProjectId,
    seat: &SeatId,
    task: &TaskId,
    run: &RunId,
) {
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("checkpoint_written_before_admission_is_ignored_after_process_restart")
        .arg("--nocapture")
        .env(CHILD_ROOT, root)
        .env(CHILD_PROJECT, serde_json::to_string(project).unwrap())
        .env(CHILD_SEAT, serde_json::to_string(seat).unwrap())
        .env(CHILD_TASK, serde_json::to_string(task).unwrap())
        .env(CHILD_RUN, serde_json::to_string(run).unwrap())
        .output()
        .unwrap();
    assert_eq!(
        child.status.code(),
        Some(86),
        "child must exit at the deterministic post-write, pre-admission crash point; stdout: {}; stderr: {}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
}

fn read_only_crash_checkpoint(
    root: &Path,
    project: &ProjectId,
    seat: &SeatId,
) -> context_compaction::SummaryCheckpoint {
    let continuity = root
        .join("artifacts")
        .join(format!("seats/{project}/{seat}/continuity"));
    let mut files = std::fs::read_dir(continuity).unwrap();
    let checkpoint_path = files.next().unwrap().unwrap().path();
    assert!(files.next().is_none(), "only the crash artifact exists");
    serde_json::from_slice(&std::fs::read(checkpoint_path).unwrap()).unwrap()
}

#[tokio::test]
async fn checkpoint_written_before_admission_is_ignored_after_process_restart() {
    run_crash_child_if_requested().await;

    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let (runtime, _tool_calls, _count_mode) = compaction_runtime_with_tool(
        root.path(),
        calls,
        Arc::new(Mutex::new(Vec::new())),
        None,
        None,
        false,
    );
    create_project_and_task(&runtime, project, seat, task).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    assert_child_crashed_after_checkpoint_write(root.path(), &project, &seat, &task, &run);

    // The child has now exited. Expire its durable lease so startup exercises stale-run recovery
    // rather than correctly refusing recovery while the owner is still live.
    super::super::expire_owner_lease_for_test(&root.path().join("store.sqlite"), &seat);

    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let (reopened, tool_calls, _count_mode) = compaction_runtime_with_tool(
        root.path(),
        calls.clone(),
        observed_requests.clone(),
        None,
        // Keep this retry below the automatic-compaction threshold so the test isolates whether
        // startup adopts the orphan, rather than starting another summary attempt from history.
        Some(7),
        false,
    );
    reopened.reconcile_startup(project, 100).await.unwrap();
    assert_eq!(
        reopened
            .context_checkpoint_references(project, seat)
            .await
            .unwrap(),
        Vec::new(),
        "a written artifact without Store admission is not a checkpoint after restart"
    );
    let orphan = read_only_crash_checkpoint(root.path(), &project, &seat);

    reopened
        .submit(RuntimeCommand::RetryInterrupted {
            command_id: CommandId::new(),
            project,
            run,
            attempt: AttemptId::new(),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "continue from durable history".into(),
                }],
            )],
            max_output_tokens: Some(1024),
        })
        .await
        .unwrap();
    let references = reopened
        .context_checkpoint_references(project, seat)
        .await
        .unwrap();
    assert_eq!(
        references,
        Vec::new(),
        "a clean retry with no new compaction must not adopt the orphaned checkpoint"
    );
    let continuity = root
        .path()
        .join("artifacts")
        .join(format!("seats/{project}/{seat}/continuity"));
    assert_eq!(
        std::fs::read_dir(continuity).unwrap().count(),
        1,
        "the interrupted checkpoint artifact remains unreferenced after retry"
    );
    assert!(
        !observed_requests
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .any(|message| message == &orphan.summary),
        "the unadmitted checkpoint summary is not included in retry provider requests"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "retry completes with the scripted tool and answer without another summary"
    );
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
