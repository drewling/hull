use super::*;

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
            AttemptId::new(),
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
            AttemptId::new(),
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
            AttemptId::new(),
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
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let patch = "*** Begin Patch\n*** Add File: created.txt\n+created\n*** Update File: updated.txt\n@@\n-before\n+after\n*** End Patch";
    let arguments = serde_json::json!({"patch": patch});
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_result.clone(),
            tool_name: "project.apply_patch",
            fragment: serde_json::to_string(&arguments).unwrap(),
            arguments,
        }),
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
            root: Some(project_root.clone()),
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
            AttemptId::new(),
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
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_result.load(Ordering::SeqCst));
    let undo = crate::cli::execute(
        &runtime,
        project,
        &project_root,
        &crate::cli::CliCommand::SeatSend {
            seat: seat.to_string(),
            text: "/undo".into(),
            route: None,
            source: None,
            effort: None,
            max_output_tokens: None,
        },
    )
    .await
    .unwrap();
    let undo: crate::ProjectUndoResult = serde_json::from_value(undo).unwrap();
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

    let held = runtime.project_write_admission_gate(project).await;
    let same_project = runtime.project_write_admission_gate(project);
    tokio::pin!(same_project);
    assert!(
        tokio::time::timeout(std::time::Duration::ZERO, &mut same_project)
            .await
            .is_err()
    );
    drop(runtime.project_write_admission_gate(ProjectId::new()).await);

    drop(held);
    drop(same_project.await);
}
