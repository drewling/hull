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
    let suffix = format!(
        "{}Run 3 — prior evidence remains here\n",
        "unchanged\n".repeat(120_000)
    );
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
        tool_turn(
            "verify",
            "project.read_file",
            serde_json::json!({"path":"updated.txt", "offset":1_200_006}),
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
    provider.requests(|requests| {
        let result = requests
            .last()
            .unwrap()
            .messages
            .iter()
            .rev()
            .flat_map(Message::content)
            .find_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result.outcome()),
                _ => None,
            })
            .unwrap();
        let ToolOutcome::Success { content } = result else {
            panic!("{result:?}")
        };
        let [ContentBlock::Text { text }] = content.as_slice() else {
            panic!("expected a page")
        };
        let page: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(page["text"], "Run 3 — prior evidence remains here\n");
        assert_eq!(page["has_more"], false);
        assert_eq!(page["complete"], false);
        assert_eq!(page["bytes_outside_page"], 1_200_006);
    });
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
    assert_file_contents(&path, "ONE\n2\n3\n");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn two_edits_in_one_batch_follow_one_full_read() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("notes.txt");
    fs::write(&path, "one\ntwo\n").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "read",
            "project.read_file",
            serde_json::json!({"path":"notes.txt"}),
        ),
        tool_calls_turn(&[
            (
                "edit-1",
                "project.edit",
                serde_json::json!({"path":"notes.txt","old_string":"one","new_string":"1"}),
            ),
            (
                "edit-2",
                "project.edit",
                serde_json::json!({"path":"notes.txt","old_string":"two","new_string":"2"}),
            ),
        ]),
        text_turn("done"),
    ]));
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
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
        "edit the file twice",
        Some(64),
    )
    .await
    .unwrap();
    assert_file_contents(&path, "1\n2\n");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn failed_patch_and_edit_keep_the_read_and_a_whole_file_page_authorizes_edits() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("notes.txt");
    fs::write(&path, "one\ntwo\n").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let bad_patch = "*** Begin Patch\n*** Update File: notes.txt\n@@\n-missing\n+x\n*** End Patch";
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "read-1",
            "project.read_file",
            serde_json::json!({"path":"notes.txt"}),
        ),
        tool_turn(
            "patch",
            "project.apply_patch",
            serde_json::json!({"patch":bad_patch}),
        ),
        tool_turn(
            "bad-edit",
            "project.edit",
            serde_json::json!({"path":"notes.txt","old_string":"absent","new_string":"x"}),
        ),
        tool_turn(
            "read-2",
            "project.read_file",
            serde_json::json!({"path":"notes.txt","offset":0,"max_bytes":65536}),
        ),
        tool_turn(
            "create-conflict",
            "project.write_file",
            serde_json::json!({"path":"notes.txt","content":"replace","expected_hash":null}),
        ),
        tool_turn(
            "edit",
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
            ToolRegistration::project_file_write(project, project_root.clone()),
            ToolRegistration::project_apply_patch(project, project_root.clone()),
        ],
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    let run = RunId::new();
    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "edit the file",
        Some(64),
    )
    .await
    .unwrap();
    assert_file_contents(&path, "one\n2\n");
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let codes: Vec<String> = transcript
        .iter()
        .flat_map(|message| message.content())
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                ToolOutcome::Error { code, .. } => Some(code.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert!(
        codes.iter().any(|code| code == "write_conflict"),
        "{codes:?}"
    );
    assert!(
        !codes.iter().any(|code| code == "read_required"),
        "{codes:?}"
    );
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
async fn code_mode_keeps_oversized_output_and_the_effects_of_its_calls() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "code",
            "code_mode",
            serde_json::json!({
                "code":"await tools[\"project.write_file\"]({path:\"made.txt\", content:\"done\", expected_hash:null}); return 'x'.repeat(100000);"
            }),
        ),
        text_turn("ok"),
    ]));
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
        host_tool_registrations(project, &project_root, root.path()),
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
        "run code",
        Some(64),
    )
    .await
    .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let outcome = transcript
        .iter()
        .flat_map(|message| message.content())
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
            _ => None,
        })
        .unwrap();
    let text = format!("{outcome:?}");
    assert!(matches!(outcome, ToolOutcome::Success { .. }), "{text}");
    assert!(
        text.contains("Output truncated") && text.contains("project.write_file: success"),
        "{text}"
    );
    assert_file_contents(&project_root.join("made.txt"), "done");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn tool_error_for(
    tool: &str,
    arguments: serde_json::Value,
    registration: impl Fn(ProjectId, std::path::PathBuf) -> ToolRegistration,
) -> (String, String, String) {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(project_root.join("notes.txt"), "before\n").unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let expected_arguments = arguments.clone();
    let runtime = test_runtime_with_tools(
        root.path(),
        tool_then_done(tool, arguments),
        vec![registration(project, project_root.clone())],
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
        "use the tool",
        Some(64),
    )
    .await
    .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().flat_map(|message| message.content()).any(|block|
        matches!(block, ContentBlock::ToolCall(call) if call.name() == tool && call.arguments() == &expected_arguments)
    ));
    let (code, message) = transcript
        .iter()
        .flat_map(|message| message.content())
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                ToolOutcome::Error { code, message } => Some((code.clone(), message.clone())),
                _ => None,
            },
            _ => None,
        })
        .unwrap_or_default();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    (
        code,
        message,
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
    )
}

#[tokio::test]
async fn write_file_explains_null_and_hash_and_never_treats_quoted_null_as_create_only() {
    for bad in [serde_json::json!("null"), serde_json::json!("abc123")] {
        let (code, message, contents) = tool_error_for(
            "project.write_file",
            serde_json::json!({"path":"notes.txt","content":"after","expected_hash":bad}),
            ToolRegistration::project_file_write,
        )
        .await;
        assert_eq!(code, "invalid_hash");
        assert!(message.contains("JSON null") && message.contains("64-character"));
        assert_eq!(contents, "before\n");
    }
    // A real null is create-only: it must not overwrite an existing file, and it is not advice.
    let (code, _, contents) = tool_error_for(
        "project.write_file",
        serde_json::json!({"path":"notes.txt","content":"after","expected_hash":null}),
        ToolRegistration::project_file_write,
    )
    .await;
    assert_ne!(code, "invalid_hash");
    assert_eq!(contents, "before\n");

    let (code, _, contents) = tool_error_for(
        "project.write_file",
        serde_json::json!({
            "path":"notes.txt",
            "content":"after",
            "expected_hash":ContentHash::sha256(b"stale").to_string(),
        }),
        ToolRegistration::project_file_write,
    )
    .await;
    assert_eq!(code, "write_conflict");
    assert_eq!(contents, "before\n");

    let (code, _, contents) = tool_error_for(
        "project.write_file",
        serde_json::json!({"path":"notes.txt","content":"after"}),
        ToolRegistration::project_file_write,
    )
    .await;
    assert_eq!(code, "invalid_tool_arguments");
    assert_eq!(contents, "before\n");
}

#[tokio::test]
async fn patch_names_the_missing_boundary_marker() {
    for (patch, expected) in [
        (
            "*** Update File: notes.txt\n*** End Patch",
            "*** Begin Patch",
        ),
        (
            "*** Begin Patch\n*** Update File: notes.txt",
            "*** End Patch",
        ),
    ] {
        let (code, message, _) = tool_error_for(
            "project.apply_patch",
            serde_json::json!({"patch":patch}),
            ToolRegistration::project_apply_patch,
        )
        .await;
        assert_eq!(code, "invalid_patch");
        assert!(message.contains(expected), "{message}");
    }
}

#[tokio::test]
async fn page_edit_with_a_wrong_offset_reports_the_range_and_where_the_text_is() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    // alpha is 2 bytes, so the page read starts at byte 2; "wörld" sits at 11 and 22 (ö is 2 bytes).
    let contents = "αbeta one wörld two wörld\n";
    fs::write(project_root.join("notes.txt"), contents).unwrap();
    let edit = |old: &str, offset: u64| serde_json::json!({"path":"notes.txt","old_string":old,"new_string":"x","offset":offset});
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "read",
            "project.read_file",
            serde_json::json!({"path":"notes.txt","offset":2}),
        ),
        tool_turn("unique", "project.edit", edit("beta one", 3)),
        tool_turn("repeated", "project.edit", edit("wörld", 12)),
        tool_turn("repeated-late", "project.edit", edit("wörld", 23)),
        tool_turn("outside", "project.edit", edit("αbeta", 2)),
        text_turn("done"),
    ]));
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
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
        "edit the file",
        Some(64),
    )
    .await
    .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let errors: Vec<String> = transcript
        .iter()
        .flat_map(|message| message.content())
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                ToolOutcome::Error { message, .. } => Some(message.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_file_contents(&project_root.join("notes.txt"), contents);
    let range = format!("bytes read: 2..{}", contents.len());
    assert_eq!(errors.len(), 4, "{errors:?}");
    assert!(
        errors[0].contains("byte offset 3")
            && errors[0].contains(&range)
            && errors[0].contains("once")
            && errors[0].contains("offset 2;"),
        "{}",
        errors[0]
    );
    assert!(
        errors[1].contains("byte offset 12") && errors[1].contains("offsets 11, 22"),
        "{}",
        errors[1]
    );
    assert!(errors[2].contains("offsets 11, 22"), "{}", errors[2]);
    assert!(errors[3].contains("does not occur"), "{}", errors[3]);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
