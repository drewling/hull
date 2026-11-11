use super::*;
use std::future::Future;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::sync::mpsc;

struct PausedReader {
    content: Cursor<Vec<u8>>,
    started: Option<tokio::sync::oneshot::Sender<()>>,
    release: mpsc::Receiver<()>,
}

impl Read for PausedReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if let Some(started) = self.started.take() {
            let _ = started.send(());
            self.release
                .recv()
                .map_err(|error| io::Error::other(error.to_string()))?;
        }
        self.content.read(buffer)
    }
}

impl Seek for PausedReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.content.seek(position)
    }
}

fn assert_file_contents(path: &std::path::Path, expected: &str) {
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}

#[tokio::test]
async fn project_edit_accepts_a_read_from_the_same_run_in_the_previous_tool_round() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(project_root.join("notes.txt"), "before").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_read_result = Arc::new(AtomicBool::new(false));
    let saw_changed_file_error = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ProjectReadThenEditProvider {
            calls: calls.clone(),
            saw_read_result: saw_read_result.clone(),
            change_file_before_edit: None,
            saw_changed_file_error: saw_changed_file_error.clone(),
            large_page_edit: false,
        }),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_edit(project, project_root.clone()),
        ],
    );
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Replace before with after",
            Some(32),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(saw_read_result.load(Ordering::SeqCst));
    assert!(!saw_changed_file_error.load(Ordering::SeqCst));
    assert_eq!(
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
        "after"
    );
}

#[tokio::test]
async fn public_project_edit_replaces_a_match_from_a_large_file_page() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let tail = "read me\n".repeat((1024 * 1024 / 8) + 1);
    fs::write(project_root.join("notes.txt"), format!("needle\n{tail}")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_read_result = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ProjectReadThenEditProvider {
            calls: calls.clone(),
            saw_read_result: saw_read_result.clone(),
            change_file_before_edit: None,
            saw_changed_file_error: Arc::new(AtomicBool::new(false)),
            large_page_edit: true,
        }),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_edit(project, project_root.clone()),
        ],
    );
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Replace the first match",
            Some(32),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(saw_read_result.load(Ordering::SeqCst));
    assert_eq!(
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
        format!("changed\n{tail}")
    );
}

#[tokio::test]
async fn project_edit_rejects_a_file_changed_after_the_authorized_read() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let file_path = project_root.join("notes.txt");
    fs::write(&file_path, "before").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_read_result = Arc::new(AtomicBool::new(false));
    let saw_changed_file_error = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ProjectReadThenEditProvider {
            calls: calls.clone(),
            saw_read_result: saw_read_result.clone(),
            change_file_before_edit: Some(file_path.clone()),
            saw_changed_file_error: saw_changed_file_error.clone(),
            large_page_edit: false,
        }),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_edit(project, project_root.clone()),
        ],
    );
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Edit only if the file has not changed",
            Some(32),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(saw_read_result.load(Ordering::SeqCst));
    assert!(saw_changed_file_error.load(Ordering::SeqCst));
    assert_eq!(fs::read_to_string(file_path).unwrap(), "external change");
}

#[tokio::test]
async fn project_patch_installs_files_and_undo_restores_previous_contents() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(project_root.join("updated.txt"), "before\n").unwrap();
    let project = ProjectId::new();
    let patch = "*** Begin Patch\n*** Add File: created.txt\n+created\n*** Update File: updated.txt\n@@\n-before\n+after\n*** End Patch";
    let provider = tool_then_done("project.apply_patch", serde_json::json!({"patch": patch}));
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::project_apply_patch(
            project,
            project_root.clone(),
        )],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "fixture".into(),
            root: project_root.clone(),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "generate".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "create and update files with a patch",
            Some(64),
        ))
        .await
        .unwrap();

    assert_file_contents(&project_root.join("created.txt"), "created\n");
    assert_file_contents(&project_root.join("updated.txt"), "after\n");
    assert_eq!(provider.request_count(), 2);
    assert!(provider.requests(|requests| has_tool_result(&requests[1])));
    let undo = runtime
        .undo_latest_project_turn(project, seat)
        .await
        .unwrap();
    assert_eq!(undo.restored_paths.len(), 2, "undo result: {undo:?}");
    assert!(
        undo.restored_paths
            .contains(&ProjectRelativePath::new("created.txt").unwrap())
    );
    assert!(
        undo.restored_paths
            .contains(&ProjectRelativePath::new("updated.txt").unwrap())
    );
    assert!(!project_root.join("created.txt").exists());
    assert_file_contents(&project_root.join("updated.txt"), "before\n");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn project_writes_wait_for_each_other_but_not_for_other_projects() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();

    let held = runtime.project_write_lock(project).await;
    let same_project = runtime.project_write_lock(project);
    tokio::pin!(same_project);
    assert!(
        tokio::time::timeout(std::time::Duration::ZERO, &mut same_project)
            .await
            .is_err()
    );
    drop(runtime.project_write_lock(ProjectId::new()).await);

    drop(held);
    drop(same_project.await);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn dropped_project_write_keeps_undo_excluded_until_install_and_snapshot_finish() {
    let directory = tempfile::tempdir().unwrap();
    let project_root = directory.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let file_path = project_root.join("notes.txt");
    fs::write(&file_path, "before").unwrap();
    let runtime = test_runtime(directory.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "fixture".into(),
            root: project_root.clone(),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "mutation".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    let run = RunId::new();
    let admission = runtime
        .store_call(move |store| {
            store.admit_generate(
                CommandId::new(),
                &hull_store::NewRun {
                    id: run,
                    target: hull_core::RunTarget::Project { project, task },
                    seat,
                    route_id: "route".to_owned(),
                    model: "model".to_owned(),
                },
                &[],
                hull_store::GenerateAdmissionOptions::default(),
            )
        })
        .await
        .unwrap();
    let context = ProjectMutationContext::new(admission.context, 1).unwrap();
    let path = ProjectRelativePath::new("notes.txt").unwrap();
    let (write_started, write_started_receiver) = tokio::sync::oneshot::channel();
    let (release_write, wait_to_release) = mpsc::channel();
    let writer_runtime = runtime.clone();
    let writer = tokio::spawn(async move {
        writer_runtime
            .write_project_file_from_reader_for_turn(
                project,
                project_root,
                &context,
                path,
                Some(ContentHash::sha256(b"before")),
                PausedReader {
                    content: Cursor::new(b"after".to_vec()),
                    started: Some(write_started),
                    release: wait_to_release,
                },
                CancellationToken::new(),
            )
            .await
    });
    write_started_receiver.await.unwrap();
    writer.abort();
    assert!(matches!(writer.await, Err(error) if error.is_cancelled()));

    let undo_runtime = runtime.clone();
    let (undo_waiting, undo_waiting_receiver) = tokio::sync::oneshot::channel();
    let undo = tokio::spawn(async move {
        let undo = undo_runtime.undo_latest_project_turn(project, seat);
        tokio::pin!(undo);
        let mut undo_waiting = Some(undo_waiting);
        std::future::poll_fn(|context| {
            let result = undo.as_mut().poll(context);
            if result.is_pending()
                && let Some(undo_waiting) = undo_waiting.take()
            {
                let _ = undo_waiting.send(());
            }
            result
        })
        .await
    });
    undo_waiting_receiver.await.unwrap();
    assert!(
        !undo.is_finished(),
        "undo must wait for the admitted file write"
    );

    release_write.send(()).unwrap();
    let result = undo.await.unwrap().unwrap();
    assert_eq!(
        result.restored_paths,
        vec![ProjectRelativePath::new("notes.txt").unwrap()]
    );
    assert_file_contents(&file_path, "before");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
