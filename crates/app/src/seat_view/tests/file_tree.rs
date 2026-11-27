use super::*;

#[gpui::test]
async fn file_dividers_resize_their_panels_at_wide_and_narrow_widths(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{Modifiers, MouseButton, point, px, size};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_runtime, data, target, seat, _) = catalog::scripted_model_fixture(
        root.path(),
        &executor,
        Arc::new(ScriptedProvider::new(vec![])),
    );
    let (view, window) = catalog::mount_catalog_view(cx, data, target, seat);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| view.update(cx, |view, cx| view.open_project_files(window, cx)));
    window
        .condition(&view, |view, _| view.file_browser_visible())
        .await;
    let outer = "resize-file-viewer";
    let inner = "resize-file-tree";
    for (selector, delta) in [(outer, px(-36.)), (inner, px(24.)), (inner, px(-24.))] {
        window.update(|window, cx| window.draw(cx).clear(cx));
        let edge = window.debug_bounds(selector).unwrap().center();
        let modifiers = Modifiers::default();
        let button = MouseButton::Left;
        let target = point(edge.x + delta, edge.y);
        window.simulate_mouse_down(edge, button, modifiers);
        window.simulate_mouse_move(point(edge.x + delta / 2., edge.y), Some(button), modifiers);
        window.simulate_mouse_move(target, Some(button), modifiers);
        window.simulate_mouse_up(target, button, modifiers);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let moved = window.debug_bounds(selector).unwrap().center().x - edge.x;
        assert_eq!(moved, delta);
        if delta == px(24.) {
            window.simulate_resize(size(px(760.), px(800.)));
            window.update(|window, cx| window.draw(cx).clear(cx));
            assert!(window.debug_bounds(outer).is_none());
        }
    }

    let edge = window.debug_bounds(inner).unwrap().center();
    let button = MouseButton::Left;
    let modifiers = Modifiers::default();
    window.simulate_mouse_down(edge, button, modifiers);
    window.simulate_mouse_move(point(px(730.), edge.y), Some(button), modifiers);
    for (limit, step) in [(740., -12.), (10., 12.)] {
        window.simulate_mouse_move(point(px(limit), edge.y), Some(button), modifiers);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let clamped = window.debug_bounds(inner).unwrap().center().x;
        window.simulate_mouse_move(point(px(limit + step), edge.y), Some(button), modifiers);
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            window.debug_bounds(inner).unwrap().center().x,
            clamped + px(step)
        );
    }
    window.simulate_mouse_up(point(px(22.), edge.y), button, modifiers);
}

#[gpui::test]
async fn file_dividers_receive_tab_focus_and_resize_with_arrow_keys(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (runtime, data, target, seat, _) = catalog::scripted_model_fixture(
        root.path(),
        &executor,
        Arc::new(ScriptedProvider::new(vec![])),
    );
    let (view, window) = catalog::mount_catalog_view(cx, data, target, seat);
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| view.update(cx, |view, cx| view.open_project_files(window, cx)));
    window
        .condition(&view, |view, _| view.file_browser_visible())
        .await;
    let (viewer_focus, tree_focus) = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.file_viewer_resize_focus.clone(),
            view.file_tree_resize_focus.clone(),
        )
    });
    let outer = "resize-file-viewer";
    let inner = "resize-file-tree";
    for (width, selector, focus) in [
        (1280., outer, &viewer_focus),
        (1280., inner, &tree_focus),
        (760., inner, &tree_focus),
    ] {
        window.simulate_resize(size(px(width), px(800.)));
        window.update(|window, cx| window.draw(cx).clear(cx));
        for _ in 0..20 {
            window.simulate_keystrokes("tab");
            window.update(|window, cx| window.draw(cx).clear(cx));
            if window.update(|window, _| focus.is_focused(window)) {
                break;
            }
        }
        assert!(
            window.update(|window, _| focus.is_focused(window)),
            "Tab reaches {selector} at {width}px"
        );
        let before = window.debug_bounds(selector).unwrap().center().x;
        window.simulate_keystrokes("right");
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            window.debug_bounds(selector).unwrap().center().x > before,
            "Right moves {selector}"
        );
        window.simulate_keystrokes("left");
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            window.debug_bounds(selector).unwrap().center().x,
            before,
            "Left moves {selector} back"
        );
        assert!(
            window.update(|window, _| focus.is_focused(window)),
            "Resizing retains focus on {selector}"
        );
    }
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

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
