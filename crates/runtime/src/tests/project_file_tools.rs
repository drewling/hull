use super::*;

pub(super) async fn create_file_project_and_task(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    root: &std::path::Path,
) {
    runtime
        .create_project(project, "fixture".into(), root.to_path_buf())
        .await
        .unwrap();
    create_test_seat(runtime, project, seat).await;
    runtime
        .create_task(project, task, "generate".into(), seat)
        .await
        .unwrap();
}

fn assert_file_contents(path: &std::path::Path, expected: &str) {
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}

#[tokio::test]
#[cfg(windows)]
async fn project_edit_preserves_crlf_after_a_whole_read() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("notes.txt");
    fs::write(&path, "before\r\n").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_read_result = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ProjectReadThenEditProvider {
            calls: calls.clone(),
            path: None,
            saw_read_result: saw_read_result.clone(),
            change_file_before_edit: None,
            saw_changed_file_error: Arc::new(AtomicBool::new(false)),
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
        "read then edit",
        Some(32),
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(saw_read_result.load(Ordering::SeqCst));
    assert_file_contents(&path, "after\r\n");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[cfg(windows)]
async fn project_edit_accepts_a_versioned_page_and_streams_the_unchanged_suffix() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("notes.txt");
    let suffix = "unchanged\n".repeat(120_000);
    fs::write(&path, format!("needle\n{suffix}")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_read_result = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ProjectReadThenEditProvider {
            calls: calls.clone(),
            path: None,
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
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "read the first page then edit needle",
        Some(32),
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(saw_read_result.load(Ordering::SeqCst));
    assert_file_contents(&path, &format!("changed\n{suffix}"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[cfg(windows)]
async fn guarded_edit_write_rechecks_a_foreign_claim_under_the_mutation_lock() {
    use crate::project_mutation::ProjectMutationWriteError;
    use std::io::Cursor;

    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("notes.txt");
    fs::write(&path, "alpha\n").unwrap();
    let project = ProjectId::new();
    let writer = SeatId::new();
    let holder = SeatId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider::new(Vec::new())),
        Vec::new(),
    );
    runtime
        .create_project(project, "fixture".into(), project_root.clone())
        .await
        .unwrap();
    create_test_seat(&runtime, project, writer).await;
    create_test_seat(&runtime, project, holder).await;

    let bound = runtime.bound_project_root(project).await.unwrap();
    let target =
        crate::project_file_write::resolve_bound_project_mutation_target(&bound, "notes.txt")
            .unwrap();
    runtime
        .set_file_claim_if_active(
            &target.identity,
            (holder, RunId::new()),
            true,
            &CancellationToken::new(),
        )
        .expect("the holder acquires the claim before the guarded write");
    let result = runtime
        .write_project_file(
            target,
            Some(ContentHash::sha256(b"alpha\n")),
            Some(Cursor::new(b"beta\n".to_vec())),
            Some(writer),
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(result, Err(ProjectMutationWriteError::Claimed(seat)) if seat == holder));
    assert_eq!(fs::read_to_string(path).unwrap(), "alpha\n");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[cfg(windows)]
async fn guarded_edit_records_save_before_a_new_same_seat_claim_can_be_set() {
    use std::io::Cursor;

    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("notes.txt");
    fs::write(&path, "alpha\n").unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let reader = SeatId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider::new(Vec::new())),
        Vec::new(),
    );
    runtime
        .create_project(project, "fixture".into(), project_root.clone())
        .await
        .unwrap();
    create_test_seat(&runtime, project, owner).await;
    create_test_seat(&runtime, project, reader).await;

    let bound = runtime.bound_project_root(project).await.unwrap();
    let target =
        crate::project_file_write::resolve_bound_project_mutation_target(&bound, "notes.txt")
            .unwrap();
    runtime
        .set_file_claim_if_active(
            &target.identity,
            (owner, RunId::new()),
            true,
            &CancellationToken::new(),
        )
        .unwrap();
    let result = runtime
        .write_project_file(
            target.clone(),
            Some(ContentHash::sha256(b"alpha\n")),
            Some(Cursor::new(b"beta\n".to_vec())),
            Some(owner),
            tokio_util::sync::CancellationToken::new(),
        )
        .await;
    assert!(result.is_ok());
    assert_eq!(fs::read_to_string(path).unwrap(), "beta\n");

    runtime
        .set_file_claim_if_active(
            &target.identity,
            (owner, RunId::new()),
            true,
            &CancellationToken::new(),
        )
        .expect("a fresh same-seat claim is serialized after the saved-state update");
    assert!(
        runtime
            .file_claim_refusal(&target.identity, reader)
            .await
            .is_some()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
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
            path: None,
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
async fn project_patch_accepts_paged_read_of_large_file() {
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
        .create_project(project, "fixture".into(), project_root.clone())
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .create_task(project, task, "generate".into(), seat)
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
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn project_edits_and_patches_chain_after_one_full_read() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("notes.txt");
    fs::write(&path, "one\ntwo\nthree\n").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let patch = "*** Begin Patch\n*** Update File: notes.txt\n@@\n-THREE\n+3\n*** End Patch";
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "read",
            "project.read_file",
            serde_json::json!({"path":"notes.txt"}),
        ),
        tool_turn(
            "edit-1",
            "project.edit",
            serde_json::json!({"path":"notes.txt","old_string":"one","new_string":"ONE"}),
        ),
        tool_turn(
            "edit-2",
            "project.edit",
            serde_json::json!({"path":"notes.txt","old_string":"three","new_string":"THREE"}),
        ),
        tool_turn(
            "patch",
            "project.apply_patch",
            serde_json::json!({"patch":patch}),
        ),
        tool_turn(
            "edit-3",
            "project.edit",
            serde_json::json!({"path":"notes.txt","old_string":"two","new_string":"2"}),
        ),
        text_turn("done"),
    ]));
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_edit(project, project_root.clone()),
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
        "edit the file several times",
        Some(64),
    )
    .await
    .unwrap();
    let expected = if cfg!(windows) {
        "ONE\n2\nTHREE\n"
    } else {
        "ONE\n2\n3\n"
    };
    assert_file_contents(&path, expected);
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
