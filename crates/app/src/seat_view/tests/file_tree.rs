use super::*;

#[gpui::test]
async fn narrow_source_view_scrolls_long_lines_and_many_rows(cx: &mut gpui::TestAppContext) {
    use super::super::file_viewer::FileContent;
    use gpui::{ScrollDelta, ScrollWheelEvent, point, px, size};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let file = root.path().join("long.rs");
    std::fs::write(
        &file,
        format!("{}\n", "let example = 42; ".repeat(100)).repeat(100),
    )
    .unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_runtime, data, target, seat, _) = catalog::scripted_model_fixture(
        root.path(),
        &executor,
        Arc::new(ScriptedProvider::new(vec![])),
    );
    let (view, window) = catalog::mount_catalog_view(cx, data, target, seat);
    window.simulate_resize(size(px(760.), px(800.)));
    window.update(|window, cx| view.update(cx, |view, cx| view.request_file(file, window, cx)));
    window
        .condition(&view, |view, _| {
            view.file_viewer
                .as_ref()
                .is_some_and(|viewer| matches!(viewer.content, FileContent::Source(_)))
        })
        .await;
    let (editor, position, before) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let FileContent::Source(editor) = &view.read(cx).file_viewer.as_ref().unwrap().content
        else {
            unreachable!("the source viewer opened")
        };
        (
            editor.clone(),
            editor.read(cx).input_bounds().center(),
            editor.read(cx).scroll_offset(),
        )
    });
    for delta in [point(px(-180.), px(0.)), point(px(0.), px(-220.))] {
        window.simulate_event(ScrollWheelEvent {
            position,
            delta: ScrollDelta::Pixels(delta),
            ..Default::default()
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
    }
    window.update(|_, cx| {
        let after = editor.read(cx).scroll_offset();
        assert!(
            after.x < before.x,
            "a source line scrolls sideways rather than wrapping"
        );
        assert!(
            after.y < before.y,
            "the source editor itself scrolls vertically"
        );
    });
}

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
