use super::*;

#[gpui::test]
async fn project_tree_expands_directory_and_opens_file(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let folder = root.path().join("nested");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("note.md"), "# Tree file").unwrap();
    let folder = folder.canonicalize().unwrap();
    let unsafe_folder = root.path().join("unsafe\u{202e}name");
    std::fs::create_dir(&unsafe_folder).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (runtime, data, target, seat, _) = catalog::scripted_model_fixture(
        root.path(),
        &executor,
        Arc::new(ScriptedProvider::new(vec![])),
    );
    let host = data.host_data();
    assert!(
        executor
            .block_on(host.list_user_directory(None, unsafe_folder.clone()))
            .is_err()
    );
    let unsafe_project = hull_core::ProjectId::new();
    executor
        .block_on(runtime.create_project(unsafe_project, "Unsafe".into(), unsafe_folder))
        .unwrap();
    assert!(
        executor
            .block_on(host.list_user_directory(Some(unsafe_project), PathBuf::new()))
            .is_err()
    );
    let (view, window) = catalog::mount_catalog_view(cx, data, target, seat);
    window.update(|window, cx| view.update(cx, |view, cx| view.open_project_files(window, cx)));
    let folder_label = folder.to_string_lossy().to_string();
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |snapshots| {
            snapshots
                .iter()
                .any(|item| item.label() == Some(folder_label.as_str()))
        },
    )
    .await;
    assert!(
        !snapshots
            .iter()
            .any(|item| item.label().is_some_and(|label| label.ends_with("note.md")))
    );
    let row = snapshots
        .iter()
        .find(|item| item.label() == Some(folder_label.as_str()))
        .unwrap();
    window.simulate_click(row.bounds().center(), Modifiers::default());
    let file_label = folder.join("note.md").to_string_lossy().to_string();
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |snapshots| {
            snapshots
                .iter()
                .any(|item| item.label() == Some(file_label.as_str()))
        },
    )
    .await;
    let row = snapshots
        .iter()
        .find(|item| item.label() == Some(file_label.as_str()))
        .unwrap();
    window.simulate_click(row.bounds().center(), Modifiers::default());
    window.condition(&view, |view, _| view.file_viewer.as_ref().is_some_and(|viewer| matches!(&viewer.content, super::super::file_viewer::FileContent::Markdown(text) if text == "# Tree file"))).await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
