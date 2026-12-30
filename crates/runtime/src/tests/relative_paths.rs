use super::*;
use std::fs;

/// Under a seat working folder, file tools and shell resolve one relative path to one file.
#[tokio::test]
async fn file_tools_and_shell_share_the_seat_working_folder() {
    let scratch = canonical_tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let user_data = scratch.path().join("user-data");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir(&user_data).unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[(
            "cd",
            "project.set_working_directory",
            serde_json::json!({"path":"sub"}),
        )]),
        tool_calls_turn(&[(
            "write",
            "project.write_file",
            serde_json::json!({"path":"note.txt","content":"hello","expected_hash":null}),
        )]),
        tool_calls_turn(&[(
            "shell",
            "shell",
            // An empty project_id means the current project; bash accepts `<(…)`.
            serde_json::json!({"command":shell_fixture::command("cat <(cat note.txt) > seen.txt","[IO.File]::WriteAllText('seen.txt', (Get-Content -Raw note.txt))"),"project_id":""}),
        )]),
        tool_calls_turn(&[(
            "read",
            "project.read_file",
            serde_json::json!({"path":"note.txt"}),
        )]),
        tool_calls_turn(&[(
            "edit",
            "project.edit",
            serde_json::json!({"path":"note.txt","old_string":"hello","new_string":"bye"}),
        )]),
        text_turn("done"),
    ]));
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    let runtime = test_runtime_with_hooks_and_tools(
        scratch.path(),
        &root,
        &user_data,
        provider,
        vec![
            ToolRegistration::project_set_working_directory(project),
            ToolRegistration::project_file_write(project),
            ToolRegistration::project_file_read(project),
            ToolRegistration::project_edit(project),
            ToolRegistration::project_shell(project),
        ],
    )
    .await;
    runtime
        .create_project(project, "fixture".into(), root.clone())
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .create_task(project, task, "generate".into(), seat)
        .await
        .unwrap();
    let mut changes = runtime.subscribe_changes();
    run_task(
        &runtime,
        RunId::new(),
        project,
        task,
        seat,
        "use a relative path everywhere",
        64,
    )
    .await
    .unwrap();

    let mut working_directory_changed = false;
    while let Ok(change) = changes.try_recv() {
        if change == (RuntimeChange::SeatWorkingDirectory { project, seat }) {
            working_directory_changed = true;
        }
    }
    assert!(
        working_directory_changed,
        "a successful folder change tells this seat's file-derived views to invalidate"
    );

    assert_eq!(
        fs::read_to_string(root.join("sub/seen.txt")).unwrap(),
        "hello"
    );
    assert_eq!(
        fs::read_to_string(root.join("sub/note.txt")).unwrap(),
        "bye"
    );
    assert!(!root.join("note.txt").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// Absolute paths need no working folder, so they keep working after it is deleted.
#[tokio::test]
async fn absolute_paths_work_after_the_working_folder_is_deleted() {
    let scratch = canonical_tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let user_data = scratch.path().join("user-data");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir(&user_data).unwrap();
    let target = root.join("abs.txt");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[(
            "cd",
            "project.set_working_directory",
            serde_json::json!({"path":"sub"}),
        )]),
        tool_calls_turn(&[(
            "shell",
            "shell",
            serde_json::json!({"command":shell_fixture::command("cd .. && rm -rf sub","Set-Location ..; [Environment]::CurrentDirectory = $PWD.Path; Remove-Item -Recurse -Force sub")}),
        )]),
        tool_calls_turn(&[(
            "write",
            "project.write_file",
            serde_json::json!({"path":target,"content":"still here","expected_hash":null}),
        )]),
        text_turn("done"),
    ]));
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    let runtime = test_runtime_with_hooks_and_tools(
        scratch.path(),
        &root,
        &user_data,
        provider,
        vec![
            ToolRegistration::project_set_working_directory(project),
            ToolRegistration::project_file_write(project),
            ToolRegistration::project_shell(project),
        ],
    )
    .await;
    runtime
        .create_project(project, "fixture".into(), root.clone())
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
        "write by absolute path",
        64,
    )
    .await
    .unwrap();

    assert!(!root.join("sub").exists());
    assert_eq!(fs::read_to_string(target).unwrap(), "still here");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
