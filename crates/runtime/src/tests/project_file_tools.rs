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

/// A seat with the given tools on a project folder, ready for one run.
struct Files {
    _root: tempfile::TempDir,
    project_root: std::path::PathBuf,
    runtime: Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
}

impl Files {
    async fn new(
        files: &[(&str, &str)],
        provider: Arc<ScriptedProvider>,
        tools: impl FnOnce(ProjectId, &std::path::Path) -> Vec<ToolRegistration>,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let project_root = root.path().join("project");
        fs::create_dir_all(&project_root).unwrap();
        for (name, contents) in files {
            fs::write(project_root.join(name), contents).unwrap();
        }
        let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
        let tools = tools(project, root.path());
        let runtime = test_runtime_with_tools(root.path(), provider, tools);
        create_file_project_and_task(&runtime, project, seat, task, &project_root).await;
        Self {
            _root: root,
            project_root,
            runtime,
            project,
            seat,
            task,
            run: RunId::new(),
        }
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.project_root.join(name)
    }

    async fn run(&self) {
        run_task(
            &self.runtime,
            self.run,
            self.project,
            self.task,
            self.seat,
            "change the files",
            64,
        )
        .await
        .unwrap();
    }

    async fn results(&self) -> Vec<ToolOutcome> {
        let history = self.runtime.load_transcript_history(self.run).await;
        history
            .unwrap()
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                _ => None,
            })
            .collect()
    }

    /// Each refused call's code and message, in order.
    async fn errors(&self) -> Vec<(String, String)> {
        let results = self.results().await.into_iter();
        results
            .filter_map(|outcome| match outcome {
                ToolOutcome::Error { code, message } => Some((code, message)),
                _ => None,
            })
            .collect()
    }

    async fn codes(&self) -> Vec<String> {
        self.errors()
            .await
            .into_iter()
            .map(|(code, _)| code)
            .collect()
    }
}

fn read(path: &str) -> Turn {
    tool_turn(
        "read",
        "project.read_file",
        serde_json::json!({"path":path}),
    )
}

fn edit(old: &str, new: &str) -> Turn {
    let arguments = serde_json::json!({"path":"notes.txt","old_string":old,"new_string":new});
    tool_turn("edit", "project.edit", arguments)
}

fn patch(patch: &str) -> Turn {
    tool_turn(
        "patch",
        "project.apply_patch",
        serde_json::json!({"patch":patch}),
    )
}

fn script(mut turns: Vec<Turn>) -> Arc<ScriptedProvider> {
    turns.push(text_turn("done"));
    Arc::new(ScriptedProvider::new(turns))
}

fn read_edit_patch(project: ProjectId, _: &std::path::Path) -> Vec<ToolRegistration> {
    vec![
        ToolRegistration::project_file_read(project),
        ToolRegistration::project_edit(project),
        ToolRegistration::project_apply_patch(project),
        ToolRegistration::project_file_write(project),
    ]
}

#[tokio::test]
async fn an_edit_or_patch_is_refused_when_the_file_changed_after_its_read() {
    let large = format!("before\n{}", "unchanged\n".repeat(120_000));
    let update = "*** Begin Patch\n*** Update File: notes.txt\n@@\n-before\n+after\n*** End Patch";
    // A whole-file read before an edit, and a paged one before a patch.
    for (contents, change) in [
        ("before", edit("before", "after")),
        (large.as_str(), patch(update)),
    ] {
        let (started, release) = gate();
        let provider = ScriptedProvider::new(vec![read("notes.txt"), change, text_turn("done")])
            .with_gate(started.clone(), release.clone());
        let files = Files::new(
            &[("notes.txt", contents)],
            Arc::new(provider),
            read_edit_patch,
        )
        .await;
        let outside = async {
            for call in 0..3 {
                started.notified().await;
                if call == 1 {
                    fs::write(files.path("notes.txt"), "external change").unwrap();
                }
                release.notify_one();
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(files.run(), outside)
        })
        .await
        .unwrap();
        assert_file_contents(&files.path("notes.txt"), "external change");
        assert_eq!(files.codes().await, ["file_changed"]);
        files.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn project_patch_accepts_paged_read_of_large_file() {
    let suffix = format!(
        "{}Run 3 — prior evidence remains here\n",
        "unchanged\n".repeat(120_000)
    );
    let contents = format!("before\n{suffix}");
    let update = "*** Begin Patch\n*** Add File: created.txt\n+created\n*** Update File: updated.txt\n@@\n-before\n+after\n*** End Patch";
    let provider = script(vec![
        read("updated.txt"),
        patch(update),
        tool_turn(
            "verify",
            "project.read_file",
            serde_json::json!({"path":"updated.txt", "offset":1_200_006}),
        ),
    ]);
    let files = Files::new(
        &[("updated.txt", &contents)],
        provider.clone(),
        read_edit_patch,
    )
    .await;
    files.run().await;

    assert_file_contents(&files.path("created.txt"), "created\n");
    assert_file_contents(&files.path("updated.txt"), &format!("after\n{suffix}"));
    let result = files.results().await.pop().unwrap();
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
    files.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn edits_and_patches_chain_after_one_full_read() {
    let update = "*** Begin Patch\n*** Update File: notes.txt\n@@\n-THREE\n+3\n*** End Patch";
    let batch = tool_calls_turn(&[
        (
            "edit-1",
            "project.edit",
            serde_json::json!({"path":"notes.txt","old_string":"one","new_string":"ONE"}),
        ),
        (
            "edit-2",
            "project.edit",
            serde_json::json!({"path":"notes.txt","old_string":"three","new_string":"THREE"}),
        ),
    ]);
    let provider = script(vec![
        read("notes.txt"),
        batch,
        patch(update),
        edit("two", "2"),
    ]);
    let files = Files::new(
        &[("notes.txt", "one\ntwo\nthree\n")],
        provider,
        read_edit_patch,
    )
    .await;
    files.run().await;
    assert_file_contents(&files.path("notes.txt"), "ONE\n2\n3\n");
    files.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn failed_patch_and_edit_keep_the_read_and_a_whole_file_page_authorizes_edits() {
    let bad_patch = "*** Begin Patch\n*** Update File: notes.txt\n@@\n-missing\n+x\n*** End Patch";
    let provider = script(vec![
        read("notes.txt"),
        patch(bad_patch),
        edit("absent", "x"),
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
        edit("two", "2"),
    ]);
    let files = Files::new(&[("notes.txt", "one\ntwo\n")], provider, read_edit_patch).await;
    files.run().await;
    assert_file_contents(&files.path("notes.txt"), "one\n2\n");
    let codes = files.codes().await;
    assert!(
        codes.iter().any(|code| code == "write_conflict"),
        "{codes:?}"
    );
    assert!(
        !codes.iter().any(|code| code == "read_required"),
        "{codes:?}"
    );
    files.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// No read, or a paged one, does not authorize a change to what the seat has not seen.
#[tokio::test]
async fn a_patch_needs_a_read_that_covers_what_it_changes() {
    let contents = format!("{}unseen marker\n", "unchanged\n".repeat(120_000));
    for (paged_read, update) in [
        (
            false,
            "*** Begin Patch\n*** Update File: large.txt\n@@\n-unseen marker\n+x\n*** End Patch",
        ),
        (
            true,
            "*** Begin Patch\n*** Delete File: large.txt\n*** End Patch",
        ),
        (
            true,
            "*** Begin Patch\n*** Update File: large.txt\n@@\n-unseen marker\n+modified\n*** End Patch",
        ),
        (
            true,
            "*** Begin Patch\n*** Update File: large.txt\n@@\n+unanchored insertion\n*** End Patch",
        ),
    ] {
        let mut turns = vec![patch(update)];
        if paged_read {
            turns.insert(0, read("large.txt"));
        }
        let files = Files::new(&[("large.txt", &contents)], script(turns), read_edit_patch).await;
        files.run().await;
        assert!(fs::read_to_string(files.path("large.txt")).unwrap() == contents);
        assert_eq!(files.codes().await, ["read_required"], "{update}");
        files.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn code_mode_keeps_oversized_output_and_the_effects_of_its_calls() {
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
                "code":r#"text('kept'); text('x'.repeat(100000)); const hidden = 'kept-out'; await tools["project.write_file"]({path:"once.txt", content:"once", expected_hash:null}); throw new Error("late failure");"#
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
    let files = Files::new(&[], provider, host_tool_registrations).await;
    files.run().await;
    let mut outcomes = files.results().await.into_iter();
    let outcome = outcomes.next().unwrap();
    let text = format!("{outcome:?}");
    assert!(matches!(outcome, ToolOutcome::Success { .. }), "{text}");
    assert!(
        text.contains("truncated") && text.contains("project.write_file: success"),
        "{text}"
    );
    // The whole output is in the file the result names.
    let saved = text.split("The full output is in ").nth(1).unwrap();
    let saved = saved.split(';').next().unwrap();
    assert_eq!(fs::read_to_string(saved).unwrap(), "x".repeat(100_000));
    fs::remove_file(saved).unwrap();
    assert_file_contents(&files.path("made.txt"), "done");
    let failure = format!("{:?}", outcomes.next().unwrap());
    assert!(
        failure.contains("kept")
            && failure.contains("late failure")
            && failure.contains("The full output is in"),
        "{failure}"
    );
    assert!(failure.len() < 70_000, "failure output must stay capped");
    assert!(!failure.contains("kept-out"));
    assert_eq!(failure.matches("project.write_file: success").count(), 1);
    assert_file_contents(&files.path("once.txt"), "once");
    let ToolOutcome::Error { code, message } = outcomes.next().unwrap() else {
        panic!("refused calls must fail the script")
    };
    assert_eq!(code, "tool_limit");
    assert_eq!(message.matches("project.read_file: success").count(), 32);
    assert!(message.contains("3 calls were not started"), "{message}");
    files.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn code_mode_can_edit_or_patch_a_file_after_reading_it() {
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
        tool_turn(
            "two-edits-at-once",
            "code_mode",
            serde_json::json!({
                "code": r#"return await Promise.all([["ONE", "1"], ["TWO", "2"]].map(([old_string, new_string]) => tools["project.edit"]({path:"notes.txt", old_string, new_string})));"#
            }),
        ),
        text_turn("done"),
    ]));
    let files = Files::new(
        &[("notes.txt", "one\ntwo\n")],
        provider,
        host_tool_registrations,
    )
    .await;
    files.run().await;
    assert_file_contents(&files.path("notes.txt"), "1\n2\n");
    files.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn one_code_mode_script_cannot_edit_from_another_scripts_read() {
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
    let files = Files::new(
        &[("notes.txt", "before\n")],
        provider,
        host_tool_registrations,
    )
    .await;
    files.run().await;
    assert_file_contents(&files.path("notes.txt"), "before\n");
    let results = format!("{:?}", files.results().await);
    assert!(results.contains("read_required"), "{results}");
    files.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn write_error(arguments: serde_json::Value) -> (String, String, String) {
    let files = Files::new(
        &[("notes.txt", "before\n")],
        script(vec![tool_turn("write", "project.write_file", arguments)]),
        read_edit_patch,
    )
    .await;
    files.run().await;
    let (code, message) = files.errors().await.pop().unwrap_or_default();
    files.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let contents = fs::read_to_string(files.path("notes.txt")).unwrap();
    (code, message, contents)
}

#[tokio::test]
async fn write_file_explains_null_and_hash_and_never_treats_quoted_null_as_create_only() {
    for bad in [serde_json::json!("null"), serde_json::json!("abc123")] {
        let (code, message, contents) = write_error(
            serde_json::json!({"path":"notes.txt","content":"after","expected_hash":bad}),
        )
        .await;
        assert_eq!(code, "invalid_hash");
        assert!(message.contains("JSON null") && message.contains("64-character"));
        assert_eq!(contents, "before\n");
    }
    // A real null is create-only: it must not overwrite an existing file, and it is not advice.
    let (code, _, contents) =
        write_error(serde_json::json!({"path":"notes.txt","content":"after","expected_hash":null}))
            .await;
    assert_ne!(code, "invalid_hash");
    assert_eq!(contents, "before\n");

    let (code, _, contents) = write_error(serde_json::json!({
        "path":"notes.txt",
        "content":"after",
        "expected_hash":ContentHash::sha256(b"stale").to_string(),
    }))
    .await;
    assert_eq!(code, "write_conflict");
    assert_eq!(contents, "before\n");

    let (code, _, contents) =
        write_error(serde_json::json!({"path":"notes.txt","content":"after"})).await;
    assert_eq!(code, "invalid_tool_arguments");
    assert_eq!(contents, "before\n");
}

#[tokio::test]
async fn a_page_edit_needs_an_offset_only_to_choose_between_matches() {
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
    let provider = script(vec![
        read(),
        edit("twin", Some(1)),
        edit("far", None),
        edit("absent", Some(0)),
        edit("only", Some(900)),
        read(),
        edit("twin", Some(9)),
    ]);
    let files = Files::new(
        &[("notes.txt", "only twin twin far | far\n")],
        provider,
        read_edit_patch,
    )
    .await;
    files.run().await;
    assert_file_contents(&files.path("notes.txt"), "new twin new far | far\n");
    let errors: Vec<String> = files.errors().await.into_iter().map(|(_, m)| m).collect();
    let [twins, elsewhere, absent] = errors.as_slice() else {
        panic!("{errors:?}");
    };
    assert!(twins.contains("offsets 5, 10"), "{twins}");
    assert!(elsewhere.contains("elsewhere in the file"), "{elsewhere}");
    assert!(absent.contains("does not occur"), "{absent}");
    files.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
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
        .send_to_seat(crate::DeliverSeatMessageInput {
            steer_busy: false,
            seat,
            message: Message::new(MessageId::new(), Role::User, content),
            execution: crate::SeatMessageExecution {
                run,
                work,
                max_output_tokens: None,
            },
        })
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
        .send_to_seat(crate::DeliverSeatMessageInput {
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
                max_output_tokens: None,
            },
        })
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap_err();
    assert!(matches!(error, RuntimeError::ImagesUnsupported { .. }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
