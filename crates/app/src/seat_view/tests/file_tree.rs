use super::*;

#[gpui::test]
async fn file_dividers_resize_their_panels_at_wide_and_narrow_widths(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{Modifiers, MouseButton, point, px, size};

    let clock = cx.executor().clone();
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
    window.update(|window, cx| window.draw(cx).clear(cx));
    clock.advance_clock(crate::interaction_motion::smooth().0);
    window.update(|window, cx| window.simulate_next_frame(cx));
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
fn retained_file_divider_drag_does_not_resize_a_reopened_panel(cx: &mut gpui::TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px, size};

    let clock = cx.executor().clone();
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
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.open_project_files(window, cx));
        window.draw(cx).clear(cx);
    });
    clock.advance_clock(crate::interaction_motion::smooth().0);
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let edge = window.debug_bounds("resize-file-viewer").unwrap().center();
    let button = MouseButton::Left;
    let modifiers = Modifiers::default();
    window.simulate_mouse_down(edge, button, modifiers);
    window.simulate_mouse_move(point(edge.x - px(18.), edge.y), Some(button), modifiers);
    let before = window.update(|window, cx| {
        assert!(cx.has_active_drag(), "mounted divider drag is active");
        view.update(cx, |view, cx| {
            view.close_file_viewer(window, cx);
            view.open_project_files(window, cx);
            view.file_viewer_width
        })
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let end = point(edge.x - px(36.), edge.y);
    window.simulate_mouse_move(end, Some(button), modifiers);
    window.simulate_mouse_up(end, button, modifiers);
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).file_viewer_width,
            before,
            "old drag cannot resize the reopened panel"
        );
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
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
        let ring = window
            .debug_bounds("resize-keyboard-focus")
            .expect("focused resize grip has a localized outline");
        assert_eq!(ring.size, size(px(7.), px(24.)));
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
async fn viewer_hands_off_focus_when_window_becomes_narrow(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size};

    cx.update(crate::theme::init_test_app);
    cx.executor().allow_parking();
    let root = TempDir::new().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (runtime, data, target, seat, _) = catalog::scripted_model_fixture(
        root.path(),
        &executor,
        Arc::new(ScriptedProvider::new(vec![])),
    );
    let (view, window) = catalog::mount_catalog_view(cx, data, target, seat);
    for focus_divider in [true, false] {
        window.simulate_resize(size(px(1280.), px(800.)));
        let opener = window.update(|window, cx| {
            view.update(cx, |view, cx| view.focus_composer(window, cx));
            let opener = window.focused(cx).expect("composer initially focused");
            view.update(cx, |view, cx| view.open_project_files(window, cx));
            window.draw(cx).clear(cx);
            if focus_divider {
                let divider = view.read(cx).file_viewer_resize_focus.clone();
                divider.focus(window, cx);
            } else {
                opener.focus(window, cx);
            }
            opener
        });
        window.simulate_resize(size(px(760.), px(800.)));
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(view.read(cx).file_panel_focus.is_focused(window));
        });

        window.simulate_keystrokes("escape");
        window.update(|window, cx| {
            assert!(
                view.read(cx).file_viewer.is_none(),
                "Escape still closes Viewer"
            );
            for _ in 0..2 {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            }
            assert!(opener.is_focused(window), "focus returns to the composer");
        });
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
#[expect(
    clippy::too_many_lines,
    reason = "One mounted tree journey from opener through keyboard navigation and back."
)]
async fn project_tree_keyboard_navigation_returns_focus_to_opener(cx: &mut gpui::TestAppContext) {
    let clock = cx.executor().clone();
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let folder = root.path().join("00-folder");
    let sibling = root.path().join("01-sibling");
    std::fs::create_dir(&folder).unwrap();
    std::fs::create_dir(&sibling).unwrap();
    let sibling = sibling.canonicalize().unwrap();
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
    let opener = window.update(|window, cx| {
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        let opener = window.focused(cx).expect("composer opener has focus");
        view.update(cx, |view, cx| view.open_project_files(window, cx));
        opener
    });
    let folder_label = folder.to_string_lossy().to_string();
    let sibling_label = sibling.to_string_lossy().to_string();
    let file_label = folder.join("note.md").to_string_lossy().to_string();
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
    let focused_label = |window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|item| item.visible() && item.focused() == Some(true))
                .and_then(|item| item.label().map(str::to_owned))
        })
    };
    let root_path = root.path().canonicalize().unwrap();
    let in_tree = |label: &str| std::path::Path::new(label).starts_with(&root_path);
    let tab_to_folder = |window: &mut gpui::VisualTestContext| {
        for _ in 0..32 {
            if focused_label(window).as_deref().is_some_and(in_tree) {
                // The tree has one tab stop; the scratch project's .hull row may precede the folder.
                for _ in 0..8 {
                    if focused_label(window).as_deref() == Some(folder_label.as_str()) {
                        return;
                    }
                    window.simulate_keystrokes("down");
                }
                panic!("Down did not reach the folder from the tree's Tab stop");
            }
            window.simulate_keystrokes("tab");
        }
        panic!("Tab did not reach any project tree row");
    };
    clock.advance_clock(crate::interaction_motion::smooth().0);
    window.update(|window, cx| window.simulate_next_frame(cx));
    tab_to_folder(window);
    for (key, expected) in [("down", &sibling_label), ("up", &folder_label)] {
        window.simulate_keystrokes(key);
        assert_eq!(focused_label(window).as_deref(), Some(expected.as_str()));
        assert!(window.update(|_, cx| matches!(
            view.read(cx).file_viewer.as_ref().unwrap().content,
            super::super::file_viewer::FileContent::Browse
        )));
    }
    window.simulate_keystrokes("right");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |snapshots| {
            snapshots
                .iter()
                .any(|item| item.label() == Some(file_label.as_str()))
        },
    )
    .await;
    assert_eq!(
        focused_label(window).as_deref(),
        Some(folder_label.as_str())
    );
    for (key, expected) in [
        ("right", &file_label),
        ("left", &folder_label),
        ("left", &folder_label),
    ] {
        window.simulate_keystrokes(key);
        assert_eq!(focused_label(window).as_deref(), Some(expected.as_str()));
    }
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.visible() && item.label() == Some(file_label.as_str()))
        );
    });
    window.simulate_keystrokes("left");
    assert_eq!(
        focused_label(window).as_deref().map(std::path::Path::new),
        Some(root_path.as_path())
    );
    window.simulate_keystrokes("left");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.visible() && item.label() == Some(folder_label.as_str()))
        );
    });
    window.simulate_keystrokes("right");
    window.simulate_keystrokes("tab");
    assert!(!focused_label(window).as_deref().is_some_and(in_tree));
    tab_to_folder(window);
    window.simulate_keystrokes("right");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |snapshots| {
            snapshots
                .iter()
                .any(|item| item.visible() && item.label() == Some(file_label.as_str()))
        },
    )
    .await;
    window.simulate_keystrokes("right");
    assert_eq!(focused_label(window).as_deref(), Some(file_label.as_str()));
    window.simulate_keystrokes("enter");
    window.condition(&view, |view, _| view.file_viewer.as_ref().is_some_and(|viewer| matches!(&viewer.content, super::super::file_viewer::FileContent::Markdown(text) if text == "# Tree file"))).await;
    window.simulate_keystrokes("escape");
    for _ in 0..3 {
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }
    window.update(|window, cx| {
        assert!(view.read(cx).file_viewer.is_none());
        assert!(
            opener.is_focused(window),
            "Close returns focus to the opener"
        );
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
