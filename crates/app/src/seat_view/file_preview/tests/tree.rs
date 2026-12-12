use super::*;
use crate::seat_view::tests::catalog;
use tempfile::TempDir;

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
        preview(&view, cx).update(cx, |view, cx| view.open_project_files(window, cx));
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
        preview(&view, cx).update(cx, |view, cx| {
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
            preview(&view, cx).read(cx).file_viewer_width,
            before,
            "old drag cannot resize the reopened panel"
        );
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn narrowing_the_window_keeps_the_chat_pane_at_its_minimum(cx: &mut gpui::TestAppContext) {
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
    window.update(|window, cx| {
        preview(&view, cx).update(cx, |view, cx| view.open_project_files(window, cx));
    });
    window
        .condition(&view, |view, cx| {
            view.file_preview.read(cx).file_browser_visible()
        })
        .await;
    for width in [1008., 1100., 1280.] {
        window.simulate_resize(size(px(width), px(800.)));
        for _ in 0..3 {
            window.update(|window, cx| window.draw(cx).clear(cx));
        }
        let chat = window.debug_bounds("seat-chat-pane").unwrap().size.width;
        let viewer = window.debug_bounds("file-viewer").unwrap().size.width;
        assert!(
            chat >= px(crate::components::CHAT_PANE_MIN_WIDTH) && viewer >= px(240.),
            "chat {chat:?} and viewer {viewer:?} at {width}px"
        );
    }
    for width in [1007., 900., 760.] {
        window.simulate_resize(size(px(width), px(800.)));
        for _ in 0..3 {
            window.update(|window, cx| window.draw(cx).clear(cx));
        }
        assert!(
            window.debug_bounds("seat-chat-pane").is_none()
                && window.debug_bounds("file-viewer").is_some(),
            "the viewer alone shows at {width}px"
        );
    }
    // Widening back restores the split.
    window.simulate_resize(size(px(1010.), px(800.)));
    for _ in 0..3 {
        window.update(|window, cx| window.draw(cx).clear(cx));
    }
    let chat = window
        .debug_bounds("seat-chat-pane")
        .map(|bounds| bounds.size.width);
    assert!(
        chat.is_some_and(|chat| chat >= px(crate::components::CHAT_PANE_MIN_WIDTH)),
        "chat pane is {chat:?} after widening to 1010px"
    );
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
    window.update(|window, cx| {
        preview(&view, cx).update(cx, |view, cx| view.open_project_files(window, cx));
    });
    window
        .condition(&view, |view, cx| {
            view.file_preview.read(cx).file_browser_visible()
        })
        .await;
    let (viewer_focus, tree_focus) = window.update(|_, cx| {
        let view = preview(&view, cx).read(cx);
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
        assert!(ring.size.width > px(0.) && ring.size.height > px(0.));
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
            preview(&view, cx).update(cx, |view, cx| view.open_project_files(window, cx));
            window.draw(cx).clear(cx);
            if focus_divider {
                let divider = preview(&view, cx).read(cx).file_viewer_resize_focus.clone();
                divider.focus(window, cx);
            } else {
                opener.focus(window, cx);
            }
            opener
        });
        window.simulate_resize(size(px(760.), px(800.)));
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(
                preview(&view, cx)
                    .read(cx)
                    .file_panel_focus
                    .is_focused(window)
            );
        });

        window.simulate_keystrokes("escape");
        window.update(|window, cx| {
            assert!(
                preview(&view, cx).read(cx).file_viewer.is_none(),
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
        preview(&view, cx).update(cx, |view, cx| view.open_project_files(window, cx));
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
            preview(&view, cx).read(cx).file_viewer.as_ref().unwrap().content,
            FileContent::Browse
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
    window.condition(&view, |view, cx| view.file_preview.read(cx).file_viewer.as_ref().is_some_and(|viewer| matches!(&viewer.content, FileContent::Markdown(text) if text == "# Tree file"))).await;
    window.simulate_keystrokes("escape");
    for _ in 0..3 {
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }
    window.update(|window, cx| {
        assert!(preview(&view, cx).read(cx).file_viewer.is_none());
        assert!(
            opener.is_focused(window),
            "Close returns focus to the opener"
        );
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn a_large_folder_renders_only_visible_rows_and_reopening_shows_new_files(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_reduce_motion(true);
    });
    let root = TempDir::new().unwrap();
    let folder = root.path().join("00-folder");
    std::fs::create_dir(&folder).unwrap();
    for index in 0..3000 {
        std::fs::write(folder.join(format!("f{index:04}.md")), "").unwrap();
    }
    let folder = folder.canonicalize().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (runtime, data, target, seat, _) = catalog::scripted_model_fixture(
        root.path(),
        &executor,
        Arc::new(ScriptedProvider::new(vec![])),
    );
    let (view, window) = catalog::mount_catalog_view(cx, data, target, seat);
    window.update(|window, cx| {
        preview(&view, cx).update(cx, |view, cx| view.open_project_files(window, cx));
    });
    let folder_label = folder.to_string_lossy().to_string();
    let wait_for = async |window: &mut gpui::VisualTestContext, name: &str| {
        let label = folder.join(name).to_string_lossy().to_string();
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |snapshots| {
                snapshots
                    .iter()
                    .any(|item| item.label() == Some(label.as_str()))
            },
        )
        .await
    };
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |snapshots| {
            snapshots
                .iter()
                .any(|item| item.label() == Some(folder_label.as_str()))
        },
    )
    .await;
    let toggle = |window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            preview(&view, cx).update(cx, |view, cx| {
                view.toggle_directory(folder.clone(), window, cx)
            })
        })
    };
    toggle(window);
    let snapshots = wait_for(window, "f0000.md").await;
    let rendered = snapshots
        .iter()
        .filter(|item| {
            item.label()
                .is_some_and(|label| std::path::Path::new(label).starts_with(&folder))
        })
        .count();
    eprintln!(
        "DEBUG {:?}",
        snapshots
            .iter()
            .filter(|i| i.label().is_some_and(|l| l.ends_with("f0000.md")
                || l.ends_with("f2999.md")
                || l.ends_with("f0040.md")
                || l.contains("Resize project")))
            .map(|i| (i.label().map(str::to_owned), i.bounds(), i.visible()))
            .collect::<Vec<_>>()
    );
    assert!(
        (1..200).contains(&rendered),
        "{rendered} of 3000 rows were built"
    );
    toggle(window);
    std::fs::write(folder.join("0000-new.md"), "").unwrap();
    toggle(window);
    wait_for(window, "0000-new.md").await;
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
