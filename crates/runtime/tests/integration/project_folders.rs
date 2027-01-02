use hull_core::{
    ContentBlock, Message, ProjectId, Role, RunId, Scope, SeatId, TaskId, ToolOutcome,
};
use hull_providers::RouteId;
use hull_runtime::{
    Runtime, ShutdownMode,
    testing::{ScriptedProvider, text_turn, tool_calls_turn},
};
use hull_store::Store;
use std::{fs, path::PathBuf, sync::Arc};

/// A lead given one request across an app and an API folder reaches each folder by name, and a
/// link or mention to either README opens the one it meant.
#[tokio::test]
async fn a_project_with_two_folders_resolves_each_path_to_the_folder_it_names() {
    let scratch = tempfile::tempdir().unwrap();
    let app = fs::canonicalize(scratch.path()).unwrap().join("app");
    let api = fs::canonicalize(scratch.path()).unwrap().join("repos/api");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(api.join("src")).unwrap();
    fs::write(app.join("README.md"), "app readme").unwrap();
    fs::write(api.join("README.md"), "api readme").unwrap();

    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let route = RouteId::from("folders-route");
    let patch = "*** Begin Patch\n*** Add File: api/NOTES.md\n+api notes\n*** End Patch\n";
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "read-api",
                "project.read_file",
                serde_json::json!({"path":"api/README.md"}),
            ),
            (
                "read-app",
                "project.read_file",
                serde_json::json!({"path":"app/README.md"}),
            ),
            (
                "patch-api",
                "project.apply_patch",
                serde_json::json!({"patch":patch}),
            ),
            (
                "cwd-api",
                "project.set_working_directory",
                serde_json::json!({"path":"api/src"}),
            ),
        ]),
        text_turn("done"),
    ]));
    let (routes, providers) =
        crate::scripted_registry(route.clone(), "folders-provider", "qa-model", provider);
    let runtime = Runtime::open_with_tools(
        scratch.path(),
        routes,
        providers,
        hull_runtime::host_tool_registrations(project, scratch.path()),
        None,
    )
    .await
    .unwrap();
    runtime
        .create_project(project, "Product".into(), app.clone())
        .await
        .unwrap();
    let added = runtime
        .add_project_folder(project, api.clone())
        .await
        .unwrap();
    assert_eq!(added.name, "api");
    runtime
        .create_seat(project, seat, "Lead".into(), "lead".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Update app and API".into(), seat)
        .await
        .unwrap();
    runtime
        .generate(
            seat,
            hull_runtime::SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                max_output_tokens: Some(256),
            },
            route,
            vec![Message::from_text(
                Role::User,
                "Read both READMEs and note the API.",
            )],
            None,
        )
        .await
        .unwrap();

    assert_eq!(
        fs::read_to_string(api.join("NOTES.md")).unwrap(),
        "api notes\n"
    );
    assert!(!app.join("api").exists());
    assert_eq!(
        runtime.seat_working_directory(project, seat).await.unwrap(),
        api.join("src")
    );
    for (link, expected) in [
        ("api/README.md", api.join("README.md")),
        ("app/README.md", app.join("README.md")),
        ("README.md", app.join("README.md")),
    ] {
        assert_eq!(
            runtime
                .resolve_user_file_path(Some(project), PathBuf::from(link))
                .await
                .unwrap(),
            expected
        );
    }
    // Hull chat has no project: a link opens the first project folder that holds the file.
    assert_eq!(
        runtime
            .resolve_user_file_path(None, PathBuf::from("api/README.md"))
            .await
            .unwrap(),
        api.join("README.md")
    );
    let missing = runtime
        .resolve_user_file_path(None, PathBuf::from("campaigns/missing.md"))
        .await
        .unwrap_err();
    assert!(missing.to_string().contains("no project folder contains"));
    // A chat link that is not where its folder puts it is looked for nearby: above that folder,
    // in the other folders and Git worktrees, then as the tail of one project file.
    let worktree = scratch.path().join("wt");
    for file in [
        app.join("docs/guide.md"),
        app.join("crates/one/src/only.rs"),
        app.join("crates/one/src/mod.rs"),
        app.join("crates/two/src/mod.rs"),
        worktree.join("fresh.md"),
    ] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "x\n").unwrap();
    }
    fs::create_dir_all(app.join(".git/worktrees/wt")).unwrap();
    let gitdir = worktree.join(".git").display().to_string();
    fs::write(app.join(".git/worktrees/wt/gitdir"), gitdir).unwrap();
    let context = hull_core::MessagePathContext {
        folders: runtime.project_folders(project).await.unwrap(),
        working_directory: app.join("crates/one"),
    };
    let find = |link: &str| runtime.find_linked_file(Some(project), context.clone(), link.into());
    for (link, expected) in [
        ("src/only.rs", app.join("crates/one/src/only.rs")),
        ("docs/guide.md", app.join("docs/guide.md")),
        ("NOTES.md", api.join("NOTES.md")),
        ("fresh.md", worktree.join("fresh.md")),
        ("./only.rs", app.join("crates/one/src/only.rs")),
        ("gone.md", app.join("crates/one/gone.md")),
        ("../gone.md", app.join("crates/one/../gone.md")),
    ] {
        let found = find(link).await.unwrap();
        // The file search names files from the canonical root.
        let canonical = |path: PathBuf| path.canonicalize().unwrap_or(path);
        assert_eq!(canonical(found), canonical(expected), "{link}");
    }
    let several = find("mod.rs").await.unwrap_err().to_string();
    assert!(several.contains("Several files match mod.rs"), "{several}");
    let mentions = runtime.project_files(project, seat).await.unwrap();
    assert!(mentions.paths.contains(&"api/README.md".to_owned()));
    assert!(mentions.paths.contains(&"app/README.md".to_owned()));
    assert_eq!(mentions.mention("api/README.md"), "api/README.md");

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let transcript = Store::open(scratch.path().join("hull.sqlite"))
        .unwrap()
        .transcripts_for_run(run)
        .unwrap();
    let assistant = transcript
        .iter()
        .filter(|record| record.message.role() == Role::Assistant)
        .collect::<Vec<_>>();
    assert!(assistant.len() >= 2);
    let first = assistant.first().unwrap().message.path_context().unwrap();
    let last = assistant.last().unwrap().message.path_context().unwrap();
    assert_eq!(first.working_directory, app);
    assert_eq!(last.working_directory, api.join("src"));
    let mut old = serde_json::to_value(&assistant.last().unwrap().message).unwrap();
    old.as_object_mut().unwrap().remove("path_context");
    assert!(
        serde_json::from_value::<Message>(old)
            .unwrap()
            .path_context()
            .is_none()
    );
    let results = transcript
        .iter()
        .flat_map(|record| record.message.content())
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(format!("{:?}", result.outcome())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(results.len(), 4, "{transcript:?}");
    assert!(results[0].contains("api readme"), "{results:?}");
    assert!(results[1].contains("app readme"), "{results:?}");
    assert!(
        transcript
            .iter()
            .flat_map(|record| record.message.content())
            .all(|block| !matches!(
                block,
                ContentBlock::ToolResult(result)
                    if matches!(result.outcome(), ToolOutcome::Error { .. })
            )),
        "{results:?}"
    );
    // The transcript keeps the path the model wrote.
    assert!(format!("{transcript:?}").contains("api/README.md"));
}
