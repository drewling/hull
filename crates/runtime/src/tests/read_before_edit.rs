use super::*;

struct FileToolsFixture {
    root: tempfile::TempDir,
    runtime: Runtime,
    provider: Arc<ScriptedProvider>,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
}

impl FileToolsFixture {
    async fn new(contents: &str, turns: Vec<Turn>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let project_root = root.path().join("project");
        fs::create_dir_all(&project_root).unwrap();
        fs::write(project_root.join("notes.txt"), contents).unwrap();
        fs::write(project_root.join("other.txt"), "unrelated").unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let provider = Arc::new(ScriptedProvider::new(turns));
        let runtime = test_runtime_with_tools(
            root.path(),
            provider.clone(),
            vec![
                ToolRegistration::project_file_read(project, &project_root),
                ToolRegistration::project_file_write(project, &project_root),
                ToolRegistration::project_edit(project, &project_root),
                ToolRegistration::project_apply_patch(project, &project_root),
                ToolRegistration::project_list_seats(project),
            ],
        );
        create_project_and_task(&runtime, project, seat, task).await;
        Self {
            root,
            runtime,
            provider,
            project,
            seat,
            task,
        }
    }

    async fn generate(&self, seat: SeatId, task: TaskId) {
        self.runtime
            .submit(generate_command(
                CommandId::new(),
                RunId::new(),
                task,
                Scope::new(self.project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "Exercise project tools",
                Some(64),
            ))
            .await
            .unwrap();
    }

    fn outcome(&self, provider_id: &str) -> ToolOutcome {
        self.provider.requests(|requests| {
            let call_id = requests
                .iter()
                .flat_map(|request| &request.messages)
                .flat_map(Message::content)
                .find_map(|block| match block {
                    ContentBlock::ToolCall(call)
                        if call
                            .provider_call_id()
                            .is_some_and(|id| id.as_str() == provider_id) =>
                    {
                        Some(call.id())
                    }
                    _ => None,
                })
                .expect("the public transcript retains the provider call identity");
            requests
                .iter()
                .flat_map(|request| &request.messages)
                .flat_map(Message::content)
                .find_map(|block| match block {
                    ContentBlock::ToolResult(result) if result.call_id() == call_id => {
                        Some(result.outcome().clone())
                    }
                    _ => None,
                })
                .expect("the public transcript returns the tool result")
        })
    }
}

#[tokio::test]
async fn paged_reads_authorize_whole_file_edits_after_unrelated_rounds_and_repeated_edits() {
    let fixture = FileToolsFixture::new("header\r\nneedle\r\ntail\r\n", vec![
        tool_turn("read", "project.read_file", serde_json::json!({"path":"notes.txt", "max_bytes":4})),
        tool_turn("unrelated", "project.read_file", serde_json::json!({"path":"other.txt"})),
        tool_turn("missing", "project.edit", serde_json::json!({"path":"notes.txt", "old_string":"missing", "new_string":"unused"})),
        tool_turn("edit", "project.edit", serde_json::json!({"path":"notes.txt", "old_string":"needle", "new_string":"middle"})),
        tool_turn("edit-again", "project.edit", serde_json::json!({"path":"notes.txt", "old_string":"middle", "new_string":"after\nextra"})),
        text_turn("done"),
    ]).await;
    fixture.generate(fixture.seat, fixture.task).await;

    assert_eq!(
        fs::read_to_string(fixture.root.path().join("project/notes.txt")).unwrap(),
        "header\r\nafter\r\nextra\r\ntail\r\n"
    );
    assert!(
        matches!(fixture.outcome("missing"), ToolOutcome::Error { code, .. } if code == "edit_match_failed")
    );
    assert!(matches!(
        fixture.outcome("edit-again"),
        ToolOutcome::Success { .. }
    ));
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn successful_writes_and_patches_authorize_edits_without_another_read() {
    let fixture = FileToolsFixture::new("before", vec![
        tool_turn("write", "project.write_file", serde_json::json!({"path":"created.txt", "content":"written", "expected_hash":null})),
        tool_turn("edit-written", "project.edit", serde_json::json!({"path":"created.txt", "old_string":"written", "new_string":"edited"})),
        tool_turn("patch", "project.apply_patch", serde_json::json!({"patch":"*** Begin Patch\n*** Update File: notes.txt\n@@\n-before\n+patched\n*** End Patch"})),
        tool_turn("edit-patched", "project.edit", serde_json::json!({"path":"notes.txt", "old_string":"patched", "new_string":"after"})),
        text_turn("done"),
    ]).await;
    fixture.generate(fixture.seat, fixture.task).await;

    assert_eq!(
        fs::read_to_string(fixture.root.path().join("project/created.txt")).unwrap(),
        "edited"
    );
    assert!(
        fs::read_to_string(fixture.root.path().join("project/notes.txt"))
            .unwrap()
            .starts_with("after")
    );
    assert!(matches!(
        fixture.outcome("edit-written"),
        ToolOutcome::Success { .. }
    ));
    assert!(matches!(
        fixture.outcome("edit-patched"),
        ToolOutcome::Success { .. }
    ));
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_read_survives_run_boundaries_but_cannot_authorize_another_seat_or_lead_tool() {
    let fixture = FileToolsFixture::new("before", vec![
        tool_turn("read", "project.read_file", serde_json::json!({"path":"notes.txt"})), text_turn("read done"),
        tool_turn("foreign", "project.edit", serde_json::json!({"path":"notes.txt", "old_string":"before", "new_string":"foreign"})),
        tool_turn("lead", "project.list_seats", serde_json::json!({})), text_turn("foreign done"),
        tool_turn("owner", "project.edit", serde_json::json!({"path":"notes.txt", "old_string":"before", "new_string":"after"})), text_turn("done"),
    ]).await;
    fixture.generate(fixture.seat, fixture.task).await;
    let other_seat = SeatId::new();
    let other_task = TaskId::new();
    fixture
        .runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project: fixture.project,
            seat: other_seat,
            name: "Other seat".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    fixture
        .runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project: fixture.project,
            task: other_task,
            title: "Other work".into(),
            queue_item: QueueItemId::new(),
            owner: other_seat,
        })
        .await
        .unwrap();
    fixture.generate(other_seat, other_task).await;
    fixture.generate(fixture.seat, fixture.task).await;

    assert!(
        matches!(fixture.outcome("foreign"), ToolOutcome::Error { code, .. } if code == "read_required")
    );
    assert!(matches!(
        fixture.outcome("lead"),
        ToolOutcome::Denied { .. }
    ));
    assert_eq!(
        fs::read_to_string(fixture.root.path().join("project/notes.txt")).unwrap(),
        "after"
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_changed_file_is_rejected_across_runs_without_overwriting_external_work() {
    let fixture = FileToolsFixture::new("before", vec![
        tool_turn("read", "project.read_file", serde_json::json!({"path":"notes.txt"})), text_turn("read done"),
        tool_turn("stale", "project.edit", serde_json::json!({"path":"notes.txt", "old_string":"external", "new_string":"overwritten"})), text_turn("done"),
    ]).await;
    fixture.generate(fixture.seat, fixture.task).await;
    let path = fixture.root.path().join("project/notes.txt");
    fs::write(&path, "external").unwrap();
    fixture.generate(fixture.seat, fixture.task).await;

    assert!(
        matches!(fixture.outcome("stale"), ToolOutcome::Error { code, message } if code == "file_changed" && message.contains("file changed since you read it"))
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "external");
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn edit_rejects_files_over_the_whole_file_read_cap_without_mutating_them() {
    let contents = "x".repeat(MAX_PROJECT_FILE_BYTES + 1);
    let fixture = FileToolsFixture::new(&contents, vec![
        tool_turn("read", "project.read_file", serde_json::json!({"path":"notes.txt", "max_bytes":4})),
        tool_turn("oversized", "project.edit", serde_json::json!({"path":"notes.txt", "old_string":"x", "new_string":"y", "replace_all":true})), text_turn("done"),
    ]).await;
    fixture.generate(fixture.seat, fixture.task).await;

    assert!(
        matches!(fixture.outcome("oversized"), ToolOutcome::Error { code, .. } if code == "edit_too_large")
    );
    assert_eq!(
        fs::read_to_string(fixture.root.path().join("project/notes.txt")).unwrap(),
        contents
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
