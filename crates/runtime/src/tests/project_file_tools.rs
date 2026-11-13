use super::*;

pub(super) async fn create_file_project_and_task(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    root: &std::path::Path,
) {
    runtime
        .create_project(
            CommandId::new(),
            project,
            "fixture".into(),
            root.to_path_buf(),
        )
        .await
        .unwrap();
    create_test_seat(runtime, project, seat).await;
    runtime
        .create_task(CommandId::new(), project, task, "generate".into(), seat)
        .await
        .unwrap();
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
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;

    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "Replace before with after",
        Some(32),
    )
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
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;

    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "Replace the first match",
        Some(32),
    )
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
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;

    generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "Edit only if the file has not changed",
        Some(32),
    )
    .await
    .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(saw_read_result.load(Ordering::SeqCst));
    assert!(saw_changed_file_error.load(Ordering::SeqCst));
    assert_eq!(fs::read_to_string(file_path).unwrap(), "external change");
}

#[tokio::test]
async fn project_patch_accepts_paged_read_of_large_file_and_undo_restores_it() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let suffix = "unchanged\n".repeat(120_000);
    fs::write(
        project_root.join("updated.txt"),
        format!("before\n{suffix}"),
    )
    .unwrap();
    let project = ProjectId::new();
    let patch = "*** Begin Patch\n*** Add File: created.txt\n+created\n*** Update File: updated.txt\n@@\n-before\n+after\n*** End Patch";
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "read",
            "project.read_file",
            serde_json::json!({"path":"updated.txt"}),
        ),
        tool_turn(
            "patch",
            "project.apply_patch",
            serde_json::json!({"patch":patch}),
        ),
        text_turn("done"),
    ]));
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_apply_patch(project, project_root.clone()),
        ],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "fixture".into(),
            project_root.clone(),
        )
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .create_task(CommandId::new(), project, task, "generate".into(), seat)
        .await
        .unwrap();

    generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "create and update files with a patch",
        Some(64),
    )
    .await
    .unwrap();

    assert_file_contents(&project_root.join("created.txt"), "created\n");
    assert_file_contents(
        &project_root.join("updated.txt"),
        &format!("after\n{suffix}"),
    );
    assert_eq!(provider.request_count(), 3);
    assert!(provider.requests(|requests| has_tool_result(&requests[2])));
    let (first, second) = tokio::join!(
        runtime.undo_latest_project_turn(project, seat),
        runtime.undo_latest_project_turn(project, seat),
    );
    let first = first.unwrap();
    let second = second.unwrap();
    assert_eq!(first.restored_paths.len() + second.restored_paths.len(), 2);
    assert!(first.conflicts.is_empty() && second.conflicts.is_empty());
    let undo = if first.restored_paths.is_empty() {
        second
    } else {
        first
    };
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
    assert_file_contents(
        &project_root.join("updated.txt"),
        &format!("before\n{suffix}"),
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn project_patch_deletes_a_completely_read_small_file() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("notes.txt");
    fs::write(&path, "before\n").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let patch = "*** Begin Patch\n*** Delete File: notes.txt\n*** End Patch";
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "read",
            "project.read_file",
            serde_json::json!({"path":"notes.txt"}),
        ),
        tool_turn(
            "patch",
            "project.apply_patch",
            serde_json::json!({"patch":patch}),
        ),
        text_turn("done"),
    ]));
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_apply_patch(project, project_root.clone()),
        ],
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "delete the file",
        Some(64),
    )
    .await
    .unwrap();
    assert!(!path.exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn project_patch_requires_a_prior_read_for_an_existing_file() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("notes.txt");
    fs::write(&path, "before\n").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let patch = "*** Begin Patch\n*** Update File: notes.txt\n@@\n-before\n+after\n*** End Patch";
    let runtime = test_runtime_with_tools(
        root.path(),
        tool_then_done("project.apply_patch", serde_json::json!({"patch":patch})),
        vec![ToolRegistration::project_apply_patch(
            project,
            project_root.clone(),
        )],
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "patch the file",
        Some(64),
    )
    .await
    .unwrap();
    assert_file_contents(&path, "before\n");
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| message.content().iter().any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "read_required")
    ))));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Drive the read, external change, patch, and transcript through public Runtime calls."
)]
async fn project_patch_rejects_file_changed_after_paged_read() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("large.txt");
    let contents = format!("before\n{}", "unchanged\n".repeat(120_000));
    fs::write(&path, &contents).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let patch = "*** Begin Patch\n*** Update File: large.txt\n@@\n-before\n+after\n*** End Patch";
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "read",
                "project.read_file",
                serde_json::json!({"path":"large.txt"}),
            ),
            tool_turn(
                "patch",
                "project.apply_patch",
                serde_json::json!({"patch": patch}),
            ),
            text_turn("done"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_apply_patch(project, project_root.clone()),
        ],
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    let worker = runtime.clone();
    let generation = tokio::spawn(async move {
        generate_command(
            &worker,
            CommandId::new(),
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "patch the file",
            Some(64),
        )
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    fs::write(&path, format!("{contents}external change\n")).unwrap();
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), generation)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        format!("{contents}external change\n")
    );
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| message.content().iter().any(|block| matches!(block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "file_changed")
    ))));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn paged_read_cannot_authorize_delete_or_unseen_patch_hunk() {
    for patch in [
        "*** Begin Patch\n*** Delete File: large.txt\n*** End Patch",
        "*** Begin Patch\n*** Update File: large.txt\n@@\n-unseen marker\n+modified\n*** End Patch",
        "*** Begin Patch\n*** Update File: large.txt\n@@\n+unanchored insertion\n*** End Patch",
    ] {
        let root = tempfile::tempdir().unwrap();
        let project_root = root.path().join("project");
        fs::create_dir_all(&project_root).unwrap();
        let path = project_root.join("large.txt");
        let contents = format!("{}unseen marker\n", "unchanged\n".repeat(120_000));
        fs::write(&path, &contents).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let provider = Arc::new(ScriptedProvider::new(vec![
            tool_turn(
                "read",
                "project.read_file",
                serde_json::json!({"path":"large.txt"}),
            ),
            tool_turn(
                "patch",
                "project.apply_patch",
                serde_json::json!({"patch":patch}),
            ),
            text_turn("done"),
        ]));
        let runtime = test_runtime_with_tools(
            root.path(),
            provider,
            vec![
                ToolRegistration::project_file_read(project, project_root.clone()),
                ToolRegistration::project_apply_patch(project, project_root.clone()),
            ],
        );
        create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
        generate_command(
            &runtime,
            CommandId::new(),
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "patch the file",
            Some(64),
        )
        .await
        .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), contents);
        let transcript = runtime.load_transcript_history(run).await.unwrap();
        assert!(transcript.iter().any(|message| message.content().iter().any(|block| matches!(block,
            ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "read_required")
        ))));
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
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
}
