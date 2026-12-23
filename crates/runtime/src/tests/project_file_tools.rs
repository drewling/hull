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
            ToolRegistration::project_file_read(project),
            ToolRegistration::project_edit(project),
        ],
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;

    run_task(
        &runtime,
        RunId::new(),
        project,
        task,
        seat,
        "Edit only if the file has not changed",
        32,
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
            ToolRegistration::project_file_read(project),
            ToolRegistration::project_apply_patch(project),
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

    run_task(
        &runtime,
        RunId::new(),
        project,
        task,
        seat,
        "create and update files with a patch",
        64,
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
            ToolRegistration::project_file_read(project),
            ToolRegistration::project_edit(project),
            ToolRegistration::project_apply_patch(project),
        ],
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    run_task(
        &runtime,
        run,
        project,
        task,
        seat,
        "edit the file several times",
        64,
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
            ToolRegistration::project_file_read(project),
            ToolRegistration::project_edit(project),
        ],
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    run_task(
        &runtime,
        RunId::new(),
        project,
        task,
        seat,
        "edit the file twice",
        64,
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
            ToolRegistration::project_file_read(project),
            ToolRegistration::project_edit(project),
            ToolRegistration::project_file_write(project),
            ToolRegistration::project_apply_patch(project),
        ],
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    let run = RunId::new();
    run_task(&runtime, run, project, task, seat, "edit the file", 64)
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
        vec![ToolRegistration::project_apply_patch(project)],
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    run_task(&runtime, run, project, task, seat, "patch the file", 64)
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
            ToolRegistration::project_file_read(project),
            ToolRegistration::project_apply_patch(project),
        ],
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    let worker = runtime.clone();
    let generation = tokio::spawn(async move {
        run_task(&worker, run, project, task, seat, "patch the file", 64).await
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
                ToolRegistration::project_file_read(project),
                ToolRegistration::project_apply_patch(project),
            ],
        );
        create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
        run_task(&runtime, run, project, task, seat, "patch the file", 64)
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
        tool_turn(
            "throw",
            "code_mode",
            serde_json::json!({
                "code":r#"text('kept'); text('x'.repeat(100000)); const hidden = 'private'; await tools["project.write_file"]({path:"once.txt", content:"once", expected_hash:null}); throw new Error("late failure");"#
            }),
        ),
        tool_turn(
            "limit",
            "code_mode",
            serde_json::json!({
                "code":r#"for (let i=0; i<35; i++) await tools["project.read_file"]({path:"made.txt"});"#
            }),
        ),
        text_turn("ok"),
    ]));
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
        host_tool_registrations(project, root.path()),
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    run_task(&runtime, run, project, task, seat, "run code", 64)
        .await
        .unwrap();
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    let mut outcomes = transcript
        .iter()
        .flat_map(|message| message.content())
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
            _ => None,
        });
    let outcome = outcomes.next().unwrap();
    let text = format!("{outcome:?}");
    assert!(matches!(outcome, ToolOutcome::Success { .. }), "{text}");
    assert!(
        text.contains("Output truncated") && text.contains("project.write_file: success"),
        "{text}"
    );
    assert_file_contents(&project_root.join("made.txt"), "done");
    let failure = format!("{:?}", outcomes.next().unwrap());
    assert!(
        failure.contains("kept")
            && failure.contains("late failure")
            && failure.contains("Output truncated"),
        "{failure}"
    );
    assert!(failure.len() < 70_000, "failure output must stay capped");
    assert!(!failure.contains("private"));
    assert_eq!(failure.matches("project.write_file: success").count(), 1);
    assert_file_contents(&project_root.join("once.txt"), "once");
    let ToolOutcome::Error { code, message } = outcomes.next().unwrap() else {
        panic!("refused calls must fail the script")
    };
    assert_eq!(code, "tool_limit");
    assert_eq!(message.matches("project.read_file: success").count(), 32);
    assert!(message.contains("3 calls were not started"), "{message}");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn code_mode_can_edit_or_patch_a_file_after_reading_it() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("notes.txt");
    fs::write(&path, "one\ntwo\n").unwrap();
    let project = ProjectId::new();
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "edit-in-code",
            "code_mode",
            serde_json::json!({
                "code": r#"await tools["project.read_file"]({path:"notes.txt"}); return await tools["project.edit"]({path:"notes.txt", old_string:"one", new_string:"ONE"});"#
            }),
        ),
        tool_turn(
            "patch-in-code",
            "code_mode",
            serde_json::json!({
                "code": r#"await tools["project.read_file"]({path:"notes.txt"}); return await tools["project.apply_patch"]({patch:"*** Begin Patch\n*** Update File: notes.txt\n@@\n-two\n+TWO\n*** End Patch"});"#
            }),
        ),
        text_turn("done"),
    ]));
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
        host_tool_registrations(project, root.path()),
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    run_task(&runtime, run, project, task, seat, "update the file", 64)
        .await
        .unwrap();
    assert_file_contents(&path, "ONE\nTWO\n");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn one_code_mode_script_cannot_edit_from_another_scripts_read() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("notes.txt");
    fs::write(&path, "before\n").unwrap();
    let project = ProjectId::new();
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "read-in-code",
                "code_mode",
                serde_json::json!({"code": r#"return await tools["project.read_file"]({path:"notes.txt"});"#}),
            ),
            (
                "edit-in-other-code",
                "code_mode",
                serde_json::json!({"code": r#"return await tools["project.edit"]({path:"notes.txt", old_string:"before", new_string:"after"});"#}),
            ),
        ]),
        text_turn("done"),
    ]));
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
        host_tool_registrations(project, root.path()),
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    run_task(&runtime, run, project, task, seat, "update the file", 64)
        .await
        .unwrap();
    assert_file_contents(&path, "before\n");
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().flat_map(|message| message.content()).any(|block| matches!(
        block,
        ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { content } if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("read_required"))))
    )));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn tool_error_for(
    tool: &str,
    arguments: serde_json::Value,
    registration: impl Fn(ProjectId) -> ToolRegistration,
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
        vec![registration(project)],
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    run_task(&runtime, run, project, task, seat, "use the tool", 64)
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
async fn a_page_edit_needs_an_offset_only_to_choose_between_matches() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let path = project_root.join("notes.txt");
    fs::write(&path, "only twin twin far | far\n").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let read = || {
        tool_turn(
            "read",
            "project.read_file",
            serde_json::json!({"path":"notes.txt","offset":0,"max_bytes":19}),
        )
    };
    let edit = |old: &str, offset: Option<u64>| {
        let mut arguments =
            serde_json::json!({"path":"notes.txt","old_string":old,"new_string":"new"});
        if let Some(offset) = offset {
            arguments["offset"] = offset.into();
        }
        tool_turn("edit", "project.edit", arguments)
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        read(),
        edit("twin", Some(1)),
        edit("far", None),
        edit("absent", Some(0)),
        edit("only", Some(900)),
        read(),
        edit("twin", Some(9)),
        text_turn("done"),
    ]));
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
        vec![
            ToolRegistration::project_file_read(project),
            ToolRegistration::project_edit(project),
        ],
    );
    create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
    let run = RunId::new();
    run_task(&runtime, run, project, task, seat, "edit the file", 64)
        .await
        .unwrap();
    assert_file_contents(&path, "new twin new far | far\n");
    let errors: Vec<String> = runtime
        .load_transcript_history(run)
        .await
        .unwrap()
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
    let [twins, elsewhere, absent] = errors.as_slice() else {
        panic!("{errors:?}");
    };
    assert!(twins.contains("offsets 5, 10"), "{twins}");
    assert!(elsewhere.contains("elsewhere in the file"), "{elsewhere}");
    assert!(absent.contains("does not occur"), "{absent}");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// Sends every route's requests to `provider`. Storing a model list reloads the real adapters.
fn route_all_to(runtime: &Runtime, provider: &Arc<ScriptedProvider>) {
    let mut registry = runtime.inner.route_registry.write().unwrap();
    for registered in registry.providers.values_mut() {
        registered.adapter = provider.clone();
    }
}

/// Runs one turn and returns what its file read gave the model, with the images it was sent.
async fn read_image_turn(
    runtime: &Runtime,
    provider: &ScriptedProvider,
    (project, seat): (Option<ProjectId>, SeatId),
    content: Vec<ContentBlock>,
) -> (RunId, ToolOutcome, Vec<(hull_core::ArtifactRef, Arc<[u8]>)>) {
    let run = RunId::new();
    let mut work = None;
    if let Some(project) = project {
        let task = TaskId::new();
        runtime
            .create_task(project, task, "look".into(), seat)
            .await
            .unwrap();
        work = Some((Scope::of_project(project), task));
    }
    runtime
        .send_to_seat_with_cancellation(
            crate::DeliverSeatMessageInput {
                steer_busy: false,
                seat,
                message: Message::new(MessageId::new(), Role::User, content),
                execution: crate::SeatMessageExecution {
                    run,
                    work,
                    route: RouteId::from("local"),
                    max_output_tokens: None,
                },
            },
            CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    provider.requests(|requests| {
        let request = requests.last().unwrap();
        let outcome = request
            .messages
            .iter()
            .rev()
            .flat_map(Message::content)
            .find_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                _ => None,
            });
        (run, outcome.unwrap(), request.images.clone())
    })
}

#[tokio::test]
async fn hull_chat_and_seats_see_a_local_image_by_path() {
    let scratch = canonical_tempfile::tempdir().unwrap();
    let (data, root) = (scratch.path().join("data"), scratch.path().join("project"));
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&root).unwrap();
    // A white block on black, with no text to describe it.
    let sheet = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(3_200, 400, |x, y| {
        image::Rgb([if x < 800 && y < 200 { 255 } else { 0 }; 3])
    }));
    let path = root.join("sheet.png");
    sheet.save(&path).unwrap();
    let original = fs::read(&path).unwrap();
    fs::write(root.join("broken.png"), &original[..original.len() / 2]).unwrap();
    sheet.save(root.join("sheet.webp")).unwrap();

    let routes = serde_json::json!({
        "default_route": "local", "routes": [{
            "id": "local", "provider_id": "local", "provider": "chat_completions",
            "endpoint": "http://127.0.0.1:9/v1", "model": "test"
        }]
    });
    fs::write(data.join("provider-routes.json"), routes.to_string()).unwrap();
    let runtime = Runtime::open_local(&data).await.unwrap();
    runtime.refresh_host_provider_routes(&data).unwrap();
    let project = ProjectId::new();
    let (seat, teammate) = (SeatId::new(), SeatId::new());
    runtime
        .create_project(project, "fixture".into(), root.clone())
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .create_seat(project, teammate, "second seat".into(), "worker".into())
        .await
        .unwrap();
    let read = |id: &str, arguments| tool_turn(id, "project.read_file", arguments);
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            read("seat", serde_json::json!({"path": "sheet.png"})),
            text_turn("seen"),
            read("teammate", serde_json::json!({"path": path})),
            text_turn("seen"),
            read(
                "chat",
                serde_json::json!({"path": path, "project_id": project}),
            ),
            text_turn("seen"),
            read("webp", serde_json::json!({"path": "sheet.webp"})),
            text_turn("seen"),
            read("broken", serde_json::json!({"path": "broken.png"})),
            text_turn("told"),
            read("text-only", serde_json::json!({"path": "sheet.png"})),
            text_turn("told"),
        ])
        .with_claude_image_limits(),
    );
    route_all_to(&runtime, &provider);
    let look = || {
        vec![ContentBlock::Text {
            text: "Look".into(),
        }]
    };

    let mut seat_run = None;
    for (reader, name) in [
        ((Some(project), seat), "sheet.png"),
        ((Some(project), teammate), path.to_str().unwrap()),
        ((None, runtime.hull_seat_id()), path.to_str().unwrap()),
    ] {
        let (run, outcome, images) = read_image_turn(&runtime, &provider, reader, look()).await;
        seat_run.get_or_insert(run);
        let ToolOutcome::Success { content } = outcome else {
            panic!("{outcome:?}")
        };
        let [
            ContentBlock::Text { text },
            ContentBlock::Image { artifact },
        ] = content.as_slice()
        else {
            panic!("{content:?}")
        };
        assert_eq!(*text, format!("{name}: 3200 x 400 pixel image, attached."));
        let [(sent, bytes)] = images.as_slice() else {
            panic!("expected one image")
        };
        assert_eq!(sent, artifact);
        // A smaller WebP copy of the same picture is sent.
        assert!(bytes.len() <= original.len());
        let copy = image::load_from_memory(bytes).unwrap();
        assert_eq!((copy.width(), copy.height()), (2_576, 322));
    }

    // A WebP file is read the same way.
    let (_, outcome, images) =
        read_image_turn(&runtime, &provider, (Some(project), seat), look()).await;
    let ToolOutcome::Success { content } = outcome else {
        panic!("{outcome:?}")
    };
    let Some(ContentBlock::Image { artifact }) = content.last() else {
        panic!("{content:?}")
    };
    assert_eq!(artifact.media_type.as_deref(), Some("image/webp"));
    let (_, bytes) = images.iter().find(|(sent, _)| sent == artifact).unwrap();
    assert_eq!(image::load_from_memory(bytes).unwrap().width(), 2_576);

    // Twenty newer images push the earlier one out of the request.
    let mut small = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(8, 8)
        .write_to(&mut small, image::ImageFormat::Png)
        .unwrap();
    let small = runtime
        .write_image_attachment(small.into_inner(), "image/png".into())
        .await
        .unwrap();
    let twenty = vec![
        ContentBlock::Image {
            artifact: small.clone()
        };
        20
    ];
    let (_, outcome, images) =
        read_image_turn(&runtime, &provider, (Some(project), seat), twenty).await;
    assert!(
        matches!(&outcome, ToolOutcome::Error { code, .. } if code == "image_read_failed"),
        "{outcome:?}"
    );
    let [(_, sent)] = images.as_slice() else {
        panic!("only the newer picture is sent")
    };
    assert_eq!(image::load_from_memory(sent).unwrap().width(), 8);
    provider.requests(|requests| {
        assert!(format!("{:?}", requests.last().unwrap().messages).contains("left out"));
    });
    assert!(fs::read(&path).unwrap() == original);

    // A text-only route retains history but does not send its old images.
    let run = runtime
        .run_record(Some(project), seat_run.unwrap())
        .await
        .unwrap()
        .unwrap();
    let route = RouteId::from(run.route_id.as_str());
    let discovered = crate::RouteModels {
        outcome: crate::RouteModelDiscovery::Complete {
            models: vec![hull_providers::ProviderModel {
                speeds: Vec::new(),
                accepts_images: Some(false),
                id: run.model.clone(),
                display_name: None,
                context_window_tokens: None,
                max_output_tokens: None,
                pricing: None,
                supported_efforts: Vec::new(),
            }],
        },
        cached: false,
        authentication_required: false,
        refused: false,
    };
    runtime
        .store_route_models(&route, &discovered)
        .await
        .unwrap();
    route_all_to(&runtime, &provider);
    let (_, outcome, images) =
        read_image_turn(&runtime, &provider, (Some(project), teammate), look()).await;
    let ToolOutcome::Error { code, message } = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(code, "images_unsupported");
    assert!(message.contains(&run.model), "{message}");
    assert!(
        images.is_empty(),
        "old images stay out of the text-only request"
    );

    let task = TaskId::new();
    runtime
        .create_task(project, task, "new image".into(), teammate)
        .await
        .unwrap();
    let error = runtime
        .send_to_seat_with_cancellation(
            crate::DeliverSeatMessageInput {
                steer_busy: false,
                seat: teammate,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![
                        ContentBlock::Text {
                            text: "Look at this".into(),
                        },
                        ContentBlock::Image {
                            artifact: small.clone(),
                        },
                    ],
                ),
                execution: crate::SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::of_project(project), task)),
                    route,
                    max_output_tokens: None,
                },
            },
            CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap_err();
    assert!(matches!(error, RuntimeError::ImagesUnsupported { .. }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
