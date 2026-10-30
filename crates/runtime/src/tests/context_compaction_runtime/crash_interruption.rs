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

    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("checkpoint_written_before_admission_is_ignored_after_process_restart")
        .arg("--nocapture")
        .env(CHILD_ROOT, root.path())
        .env(CHILD_PROJECT, serde_json::to_string(&project).unwrap())
        .env(CHILD_SEAT, serde_json::to_string(&seat).unwrap())
        .env(CHILD_TASK, serde_json::to_string(&task).unwrap())
        .env(CHILD_RUN, serde_json::to_string(&run).unwrap())
        .output()
        .unwrap();
    assert_eq!(
        child.status.code(),
        Some(86),
        "child must exit at the deterministic post-write, pre-admission crash point; stdout: {}; stderr: {}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );

    let calls = Arc::new(AtomicUsize::new(0));
    let (reopened, tool_calls, _count_mode) = compaction_runtime_with_tool(
        root.path(),
        calls.clone(),
        Arc::new(Mutex::new(Vec::new())),
        None,
        None,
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
    let continuity = root
        .path()
        .join("artifacts")
        .join(format!("seats/{project}/{seat}/continuity"));
    assert_eq!(
        std::fs::read_dir(continuity).unwrap().count(),
        1,
        "the interrupted checkpoint artifact remains unreferenced"
    );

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
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "retry completes with the scripted tool and answer without another summary"
    );
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
