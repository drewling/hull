use super::*;
use crate::seat_view::SeatView;
use crate::seat_view::tests::{SeatViewFocusHarness, catalog::scripted_model_fixture};
use gpui::Modifiers;
use hull_runtime::testing::ScriptedProvider;
use std::sync::Arc;

mod tree;

fn preview(view: &gpui::Entity<SeatView>, cx: &gpui::App) -> gpui::Entity<FilePreview> {
    view.read(cx).file_preview.clone()
}

#[gpui::test]
async fn retained_image_retry_only_reopens_the_displayed_failed_image(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::InputEvent as _;

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("broken.png");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) = scripted_model_fixture(root.path(), &executor, provider);
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap(),
    });
    window.simulate_resize(gpui::size(px(760.), px(480.)));
    for (active, replace) in [(true, true), (false, false), (true, false)] {
        window.update(|window, cx| {
            preview(&harness.read(cx).view, cx).update(cx, |view, cx| {
                view.set_active(true);
                view.file_viewer = Some(FileViewer {
                    path: path.clone(),
                    lines: None,
                    content: file_content(&path, b"not a PNG".to_vec(), None, window, cx),
                });
                cx.notify();
            });
        });
        let snapshots = crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| {
                items
                    .iter()
                    .any(|item| item.visible() && item.label() == Some("Retry"))
            },
        )
        .await;
        let position = snapshots
            .iter()
            .find(|item| item.visible() && item.label() == Some("Retry"))
            .unwrap()
            .bounds()
            .center();
        window.update(|window, cx| {
            window.dispatch_event(
                gpui::MouseDownEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            let view = preview(&harness.read(cx).view, cx);
            view.update(cx, |view, cx| {
                view.set_active(active);
                if replace {
                    view.file_viewer = Some(FileViewer {
                        path: path.clone(),
                        lines: None,
                        content: file_content(&path, b"also not a PNG".to_vec(), None, window, cx),
                    });
                    cx.notify();
                }
            });
            let focus = window.focused(cx);
            window.dispatch_event(
                gpui::MouseUpEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
            view.update(cx, |view, cx| {
                let admitted = active && !replace;
                assert_eq!(
                    view.file_viewer_task.is_some(),
                    admitted,
                    "only the live displayed image Retry may start a read"
                );
                if !admitted {
                    assert_eq!(window.focused(cx), focus);
                }
                drop(view.file_viewer_task.take());
            });
        });
    }
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn unsupported_file_open_does_not_prompt(cx: &mut gpui::TestAppContext) {
    use gpui::InputEvent as _;

    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.reset_prompt_builder();
    });
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("first.zip");
    let replacement = path.with_file_name("second.zip");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) = scripted_model_fixture(root.path(), &executor, provider);
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap(),
    });
    window.simulate_resize(gpui::size(px(760.), px(480.)));
    for stale in [true, false] {
        window.update(|window, cx| {
            let view = preview(&harness.read(cx).view, cx);
            view.update(cx, |view, cx| {
                view.file_viewer = Some(FileViewer {
                    path: path.clone(),
                    lines: None,
                    content: FileContent::Unsupported,
                });
                cx.notify();
            });
            window.draw(cx).clear(cx);
            let position = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == Some("Open in default app"))
                .expect("mounted Open action")
                .bounds()
                .center();
            window.dispatch_event(
                gpui::MouseDownEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            if stale {
                view.update(cx, |view, cx| {
                    view.file_viewer = Some(FileViewer {
                        path: replacement.clone(),
                        lines: None,
                        content: FileContent::Unsupported,
                    });
                    cx.notify();
                });
            }
            window.dispatch_event(
                gpui::MouseUpEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
        });
        assert!(!window.has_pending_prompt());
    }
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises one mounted narrow viewer journey."
)]
async fn invalid_image_shows_the_file_error_and_retry(cx: &mut gpui::TestAppContext) {
    use crate::test_wait::RealCondition as _;
    let clock = cx.executor().clone();
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("broken.png"), b"not a png").unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) = scripted_model_fixture(root.path(), &executor, provider);
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap(),
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.simulate_resize(gpui::size(px(1280.), px(800.)));
    window.update(|window, cx| {
        preview(&view, cx).update(cx, |view, cx| {
            view.request_file(root.path().join("broken.png"), None, window, cx);
        });
    });
    window
        .real_condition_for(
            &view,
            std::time::Duration::from_secs(10),
            "image read",
            |view, cx| {
                view.file_preview
                    .read(cx)
                    .file_viewer
                    .as_ref()
                    .is_some_and(|viewer| matches!(viewer.content, FileContent::Image(_)))
            },
        )
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    clock.advance_clock(crate::interaction_motion::smooth().0);
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| item.visible()
            && item.role() == Some(gpui::Role::Status)
            && item.label() == Some("Couldn’t open this file.")));
        assert!(snapshots.iter().any(|item| item.visible()
            && item.role() == Some(gpui::Role::Button)
            && item.label() == Some("Retry")));
    });
    let body = window
        .debug_bounds("file-viewer-content")
        .expect("viewer body");
    let message = window
        .debug_bounds("file-viewer-error-message")
        .expect("image error message");
    assert!((message.center().x - body.center().x).abs() <= px(1.));
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn closing_the_wide_viewer_keeps_the_file_drawn_until_the_split_has_shut(
    cx: &mut gpui::TestAppContext,
) {
    use crate::test_wait::RealCondition as _;
    let clock = cx.executor().clone();
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("photo.jpg"),
        include_bytes!("../tests/seat-chat.jpg"),
    )
    .unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) = scripted_model_fixture(root.path(), &executor, provider);
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap(),
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.simulate_resize(gpui::size(px(1280.), px(800.)));
    window.update(|window, cx| {
        preview(&view, cx).update(cx, |view, cx| {
            view.request_file(root.path().join("photo.jpg"), None, window, cx);
        });
    });
    window
        .real_condition_for(
            &view,
            std::time::Duration::from_secs(10),
            "file read",
            |view, cx| {
                matches!(
                    view.file_preview
                        .read(cx)
                        .file_viewer
                        .as_ref()
                        .map(|v| &v.content),
                    Some(FileContent::Image(_))
                )
            },
        )
        .await;
    window.run_until_parked();
    clock.advance_clock(crate::interaction_motion::smooth().0);
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let image = window.update(|window, cx| {
        let preview = preview(&view, cx);
        let FileContent::Image(image) = &preview.read(cx).file_viewer.as_ref().unwrap().content
        else {
            unreachable!()
        };
        let image = image.read(cx).clone();
        preview.update(cx, |view, cx| view.close_file_viewer(window, cx));
        window.draw(cx).clear(cx);
        assert!(image.is_asset_cached(cx));
        image
    });
    assert!(!window.update(|_, cx| preview(&view, cx).read(cx).is_open()));
    assert!(
        window.debug_bounds("file-viewer").is_some(),
        "the outgoing file stays drawn while the split shrinks"
    );
    clock.advance_clock(crate::interaction_motion::smooth().0);
    for _ in 0..3 {
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }
    assert!(
        window.debug_bounds("file-viewer").is_none(),
        "the outgoing file is released once the split has shut"
    );
    assert!(!window.update(|_, cx| image.is_asset_cached(cx)));
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The retry and close preserve one mounted draft journey."
)]
async fn file_viewer_retries_and_restores_the_draft_after_narrow_close(
    cx: &mut gpui::TestAppContext,
) {
    use crate::test_wait::RealCondition as _;
    use gpui::Focusable as _;
    let clock = cx.executor().clone();
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) = scripted_model_fixture(root.path(), &executor, provider);
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap(),
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.simulate_resize(gpui::size(px(1280.), px(800.)));
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Keep this draft");
    let path = std::fs::canonicalize(root.path()).unwrap().join("later.md");
    window.update(|window, cx| {
        let transcript = view.read(cx).transcript.downgrade();
        crate::transcript::links::open_link(&transcript, "later.md", None, window, cx);
    });
    window
        .real_condition_for(
            &view,
            std::time::Duration::from_secs(10),
            "missing file shown",
            |view, cx| {
                view.file_preview
                    .read(cx)
                    .file_viewer
                    .as_ref()
                    .is_some_and(|viewer| {
                        viewer.path == path && matches!(viewer.content, FileContent::Error(_))
                    })
            },
        )
        .await;
    std::fs::write(&path, "# Opened\nScratch content").unwrap();
    window.update(|window, cx| window.draw(cx).clear(cx));
    clock.advance_clock(crate::interaction_motion::smooth().0);
    let retry = window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| item.visible()
            && item.role() == Some(gpui::Role::Status)
            && item.label() == Some("Couldn’t open this file.")));
        snapshots
            .iter()
            .find(|item| item.visible() && item.label() == Some("Retry"))
            .expect("file error offers a visible Retry")
            .bounds()
    });
    assert!(
        window.debug_bounds("file-viewer-error-reason").is_some(),
        "the error says why the file could not be opened"
    );
    window.simulate_click(retry.center(), Modifiers::default());
    window.real_condition_for(&view, std::time::Duration::from_secs(10), "retry loads file", |view, cx| {
        view.file_preview.read(cx).file_viewer.as_ref().is_some_and(|viewer| {
            viewer.path == path
                && matches!(&viewer.content, FileContent::Markdown(text) if text == "# Opened\nScratch content")
        })
    }).await;
    window.simulate_resize(gpui::size(px(760.), px(700.)));
    window.update(|window, cx| {
        preview(&view, cx).update(cx, |view, cx| {
            view.close_file_viewer(window, cx);
            view.open_project_files(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    assert!(window.update(|_, cx| preview(&view, cx).read(cx).file_browser_visible()));
    window.simulate_keystrokes("escape");
    window
        .condition(&view, |view, cx| {
            view.file_preview.read(cx).file_viewer.is_none()
        })
        .await;
    window.run_until_parked();
    window.update(|window, cx| {
        for _ in 0..2 {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        }
        let editor = view.read(cx).editor.read(cx);
        assert_eq!(editor.value(), "Keep this draft");
        assert!(
            editor.focus_handle(cx).is_focused(window),
            "closing a quickly reopened viewer restores composer focus"
        );
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn cited_lines_open_scrolled_to_the_line_and_marked(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("long.rs");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) = scripted_model_fixture(root.path(), &executor, provider);
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap(),
    });
    window.simulate_resize(gpui::size(px(900.), px(400.)));
    let source = (1..=200)
        .map(|n| format!("let line_{n} = {n};\n"))
        .collect::<String>();
    window.update(|window, cx| {
        preview(&harness.read(cx).view, cx).update(cx, |view, cx| {
            view.set_active(true);
            view.file_viewer = Some(FileViewer {
                path: path.clone(),
                lines: Some(120..=122),
                content: file_content(&path, source.into_bytes(), Some(120..=122), window, cx),
            });
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let view = preview(&harness.read(cx).view, cx);
        let Some(FileContent::Source(editor)) =
            view.read(cx).file_viewer.as_ref().map(|v| &v.content)
        else {
            panic!("a cited file opens as source");
        };
        let scrolled = -editor.read(cx).scroll_offset().y;
        assert_eq!(
            scrolled,
            px((120 - 1 - CITED_LINES_ABOVE) as f32 * FILE_VIEWER_SOURCE_LINE_HEIGHT),
            "the cited line is the visible top plus a few lines of context"
        );
    });
    assert_eq!(super::line_bytes("a\nb\nc\n", &(2..=3)), Some(2..6));
    assert_eq!(super::line_bytes("a\n\nc", &(2..=2)), Some(2..3));
    assert_eq!(super::line_bytes("a\nb", &(5..=6)), None);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn changed_and_deleted_project_files_open_current_git_changes(cx: &mut gpui::TestAppContext) {
    use std::process::Command;

    fn git(root: &std::path::Path, arguments: &[&str]) {
        let output = Command::new("git")
            .current_dir(root)
            .args(arguments)
            .output()
            .expect("run Git");
        assert!(
            output.status.success(),
            "git {arguments:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_reduce_motion(true));
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let changed = root.join("changed.txt");
    let deleted = root.join("deleted.txt");
    std::fs::write(&changed, "before\n").unwrap();
    std::fs::write(&deleted, "gone\n").unwrap();
    let inner = root.join("sub/inner.txt");
    std::fs::create_dir(root.join("sub")).unwrap();
    std::fs::write(&inner, "old\n").unwrap();
    git(&root, &["init", "--quiet"]);
    // The Hull fixture writes its own state beside the project; it is not part of the checkout.
    std::fs::write(
        root.join(".git/info/exclude"),
        ".hull/\nhull.sqlite*\nprovider-routes.json\n",
    )
    .unwrap();
    git(&root, &["add", "."]);
    git(
        &root,
        &[
            "-c",
            "user.name=Hull tests",
            "-c",
            "user.email=hull-tests@example.invalid",
            "commit",
            "--quiet",
            "-m",
            "baseline",
        ],
    );
    std::fs::write(&changed, "after\n").unwrap();
    std::fs::remove_file(&deleted).unwrap();
    std::fs::write(&inner, "new\n").unwrap();
    let added = root.join("added.txt");
    std::fs::write(&added, "fresh\n").unwrap();

    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) = scripted_model_fixture(&root, &executor, provider);
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap(),
    });
    window.simulate_resize(gpui::size(px(900.), px(600.)));
    let view = window.update(|_, cx| preview(&harness.read(cx).view, cx));
    window.update(|window, cx| {
        view.update(cx, |preview, cx| {
            preview.set_active(true);
            preview.open_project_files(window, cx);
        });
    });
    window
        .condition(&view, |view, _| {
            view.file_tree.as_ref().is_some_and(|tree| {
                tree.status(&changed) == Some(hull_runtime::GitFileStatus::Modified)
                    && tree.status(&deleted) == Some(hull_runtime::GitFileStatus::Deleted)
            })
        })
        .await;

    window.update(|window, cx| {
        view.update(cx, |preview, cx| {
            preview.request_file(changed.clone(), None, window, cx);
        });
    });
    window
        .condition(&view, |view, cx| {
            matches!(
                view.file_viewer.as_ref().map(|viewer| &viewer.content),
                Some(FileContent::Source(editor)) if editor.read(cx).value() == "after\n"
            )
        })
        .await;

    window.update(|window, cx| {
        view.update(cx, |preview, cx| {
            preview.request_git_diff(changed.clone(), window, cx);
        });
    });
    window
        .condition(&view, |view, cx| {
            matches!(
                view.file_viewer.as_ref().map(|viewer| &viewer.content),
                Some(FileContent::GitChanges(editor, _))
                    if editor.read(cx).value().contains("-before\n")
                        && editor.read(cx).value().contains("+after\n")
            )
        })
        .await;

    std::fs::write(&changed, "latest\n").unwrap();
    window.update(|window, cx| {
        view.update(cx, |preview, cx| {
            preview.refresh_open_file(window, cx);
        });
    });
    window
        .condition(&view, |view, cx| {
            matches!(
                view.file_viewer.as_ref().map(|viewer| &viewer.content),
                Some(FileContent::GitChanges(editor, _)) if editor.read(cx).value().contains("+latest\n")
            )
        })
        .await;

    window.update(|window, cx| {
        view.update(cx, |preview, cx| {
            preview.request_git_diff(deleted.clone(), window, cx);
        });
    });
    window
        .condition(&view, |view, cx| {
            matches!(
                view.file_viewer.as_ref().map(|viewer| &viewer.content),
                Some(FileContent::GitChanges(editor, _)) if editor.read(cx).value().contains("-gone\n")
            )
        })
        .await;

    // The flat list holds the modified file in the collapsed folder, the new file and the
    // deletion together, and Next change steps through them without leaving the diff.
    window.update(|_, cx| view.update(cx, |preview, cx| preview.toggle_changes_only(cx)));
    let listed = |view: &FilePreview| {
        view.file_tree.as_ref().map(|tree| {
            tree.rows
                .iter()
                .map(|(path, _, _)| path.clone())
                .collect::<Vec<_>>()
        })
    };
    window
        .condition(&view, |view, _| {
            listed(view)
                == Some(vec![
                    added.clone(),
                    changed.clone(),
                    deleted.clone(),
                    inner.clone(),
                ])
        })
        .await;
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    let marker_edges = [&added, &changed, &deleted, &inner].map(|path| {
        let name = path.file_name().unwrap().display();
        window
            .debug_bounds(Box::leak(format!("file-status-{name}").into_boxed_str()))
            .expect("every changed file shows its status")
            .right()
    });
    assert!(
        marker_edges.iter().all(|edge| *edge == marker_edges[0]),
        "status markers share the panel's right edge: {marker_edges:?}"
    );
    window.update(|window, cx| view.update(cx, |preview, cx| preview.step_change(-1, window, cx)));
    window
        .condition(&view, |view, cx| {
            matches!(
                view.file_viewer.as_ref().map(|viewer| (&viewer.path, &viewer.content)),
                Some((path, FileContent::GitChanges(editor, _)))
                    if path == &changed && editor.read(cx).value().contains("+latest\n")
            )
        })
        .await;
    window.update(|window, cx| view.update(cx, |preview, cx| preview.step_change(1, window, cx)));
    window.update(|window, cx| view.update(cx, |preview, cx| preview.step_change(1, window, cx)));
    window
        .condition(&view, |view, cx| {
            matches!(
                view.file_viewer.as_ref().map(|viewer| (&viewer.path, &viewer.content)),
                Some((path, FileContent::GitChanges(editor, _)))
                    if path == &inner && editor.read(cx).value().contains("+new\n")
            )
        })
        .await;

    // A later edit reaches the list, and a clean checkout leaves it empty.
    git(&root, &["add", "."]);
    git(
        &root,
        &[
            "-c",
            "user.name=Hull tests",
            "-c",
            "user.email=hull-tests@example.invalid",
            "commit",
            "--quiet",
            "-m",
            "everything",
        ],
    );
    window
        .update(|window, cx| view.update(cx, |preview, cx| preview.refresh_open_file(window, cx)));
    window
        .condition(&view, |view, _| listed(view) == Some(vec![]))
        .await;
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

/// A valid PDF with `count` blank pages, 300 pt tall; page `n` is `100 * (n + 1)` pt wide.
fn blank_pdf(count: usize) -> Vec<u8> {
    let kids = (0..count)
        .map(|index| format!("{} 0 R", index + 3))
        .collect::<Vec<_>>()
        .join(" ");
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>"),
    ];
    objects.extend((1..=count).map(|page| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} 300] >>",
            100 * (page + 1)
        )
    }));
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend(format!("{} 0 obj\n{object}\nendobj\n", index + 1).bytes());
    }
    let xref = pdf.len();
    pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        pdf.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    pdf.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    pdf
}

#[gpui::test]
async fn refresh_replaces_an_initial_pdf_error_with_the_saved_document(
    cx: &mut gpui::TestAppContext,
) {
    use crate::test_wait::RealCondition as _;

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("replaced.pdf");
    std::fs::write(&path, b"not a PDF").unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) = scripted_model_fixture(root.path(), &executor, provider);
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap(),
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        preview(&view, cx).update(cx, |preview, cx| {
            preview.request_file(path.clone(), None, window, cx);
        });
    });
    window
        .real_condition_for(
            &view,
            std::time::Duration::from_secs(10),
            "initial PDF failure",
            |view, cx| {
                matches!(
                    view.file_preview.read(cx).file_viewer,
                    Some(FileViewer {
                        content: FileContent::Error(_),
                        ..
                    })
                )
            },
        )
        .await;

    std::fs::write(&path, blank_pdf(1)).unwrap();
    window.update(|window, cx| {
        preview(&view, cx).update(cx, |preview, cx| preview.refresh_open_file(window, cx));
    });
    window
        .real_condition_for(
            &view,
            std::time::Duration::from_secs(10),
            "saved PDF",
            |view, cx| {
                matches!(
                    view.file_preview.read(cx).file_viewer,
                    Some(FileViewer {
                        content: FileContent::Pdf(_),
                        ..
                    })
                )
            },
        )
        .await;
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "One mounted journey from the PDF link through paging and back to the composer."
)]
async fn pdf_link_pages_beside_the_conversation(cx: &mut gpui::TestAppContext) {
    use crate::test_wait::RealCondition as _;
    use gpui::Focusable as _;
    let clock = cx.executor().clone();
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let path = std::fs::canonicalize(root.path())
        .unwrap()
        .join("proof.pdf");
    std::fs::write(&path, blank_pdf(3)).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) = scripted_model_fixture(root.path(), &executor, provider);
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap(),
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.simulate_resize(gpui::size(px(1280.), px(800.)));
    window.update(|window, cx| {
        let transcript = view.read(cx).transcript.downgrade();
        crate::transcript::links::open_link(&transcript, "proof.pdf", None, window, cx);
    });
    // Each page has its own width, so the drawn image says which page rendered, at Retina scale.
    let shows_page = |view: &SeatView, page: usize, cx: &gpui::App| {
        view.file_preview
            .read(cx)
            .file_viewer
            .as_ref()
            .is_some_and(|viewer| {
                matches!(&viewer.content, FileContent::Pdf(pages)
                if pages.page == page
                    && pages.document.page_count() == 3
                    && pages.image.as_ref().is_some_and(|image| {
                        image.size(0).width.0 == 200 * (i32::try_from(page).unwrap() + 1)
                            && image.size(0).height.0 == 600
                    }))
            })
    };
    window
        .real_condition_for(
            &view,
            std::time::Duration::from_secs(10),
            "PDF opens",
            |view, cx| shows_page(view, 1, cx),
        )
        .await;
    // Let the viewer finish sliding open before measuring and reading its controls.
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    clock.advance_clock(crate::interaction_motion::smooth().0);
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let page = window.debug_bounds("pdf-page").expect("page drawn");
    assert!(
        (f32::from(page.size.height) - f32::from(page.size.width) * 1.5).abs() < 2.0,
        "the 200 x 300 pt page keeps its shape at the viewer's width: {page:?}"
    );
    let shown = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter(|item| item.visible())
            .filter_map(|item| item.label().map(str::to_owned))
            .collect::<Vec<_>>()
    });
    for label in ["Next page", "Open in default app"] {
        assert!(shown.iter().any(|shown| shown == label), "{label} shown");
    }

    // The opened viewer has focus, so the arrow keys page through the document.
    window.simulate_keystrokes("right");
    window
        .real_condition_for(
            &view,
            std::time::Duration::from_secs(10),
            "Right shows page 2",
            |view, cx| shows_page(view, 2, cx),
        )
        .await;
    let next = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Next page"))
            .expect("Next page button")
            .bounds()
    });
    window.simulate_click(next.center(), Modifiers::default());
    window
        .real_condition_for(
            &view,
            std::time::Duration::from_secs(10),
            "Next page shows page 3",
            |view, cx| shows_page(view, 3, cx),
        )
        .await;
    window.simulate_keystrokes("right");
    assert!(
        window.update(|_, cx| shows_page(view.read(cx), 3, cx)),
        "the last page stays put"
    );
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.visible() && item.label() == Some("Previous page")),
            "Previous page is available after the first page"
        );
    });

    // The reply composer stays usable beside the open document.
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Page two looks right");
    window.simulate_keystrokes("left");
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(shows_page(view, 3, cx), "composer keys do not turn pages");
        assert!(view.editor.focus_handle(cx).is_focused(window));
        assert_eq!(view.editor.read(cx).value(), "Page two looks right");
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

trait Follows {
    async fn follows(
        &mut self,
        clock: &gpui::BackgroundExecutor,
        view: &gpui::Entity<SeatView>,
        expected: &'static str,
        predicate: impl FnMut(&mut SeatView, &mut gpui::Context<SeatView>) -> bool,
    );
}

impl Follows for gpui::VisualTestContext {
    /// Waits for a real file event; the viewer's quiet period runs on the simulated clock, so each
    /// poll advances it.
    #[expect(
        clippy::disallowed_methods,
        reason = "File events arrive from a real watcher thread."
    )]
    async fn follows(
        &mut self,
        clock: &gpui::BackgroundExecutor,
        view: &gpui::Entity<SeatView>,
        expected: &'static str,
        mut predicate: impl FnMut(&mut SeatView, &mut gpui::Context<SeatView>) -> bool,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            clock.advance_clock(super::FILE_WATCH_QUIET * 2);
            if view.update(self, &mut predicate) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {expected}"
            );
            self.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

/// A file saved elsewhere while it is open is redrawn without a request; a deleted one stays
/// visible, marked stale, until it is written again.
#[gpui::test]
async fn an_open_file_follows_saves_made_elsewhere(cx: &mut gpui::TestAppContext) {
    use crate::test_wait::RealCondition as _;
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let clock = cx.executor();
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("notes.md");
    std::fs::write(&file, "first").unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) = scripted_model_fixture(root.path(), &executor, provider);
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap(),
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        preview(&view, cx).update(cx, |view, cx| {
            view.request_file(file.clone(), None, window, cx);
        });
    });
    let shows = |text: &'static str| {
        move |view: &mut SeatView, cx: &mut gpui::Context<SeatView>| {
            matches!(
                view.file_preview.read(cx).file_viewer.as_ref().map(|v| &v.content),
                Some(FileContent::Markdown(shown)) if shown == text
            )
        }
    };
    let wait = std::time::Duration::from_secs(10);
    window
        .real_condition_for(&view, wait, "first read", shows("first"))
        .await;
    // An atomic replacement, as an editor saves, with no refresh requested by the test.
    let staged = root.path().join(".notes.md.tmp");
    std::fs::write(&staged, "second").unwrap();
    std::fs::rename(&staged, &file).unwrap();
    window
        .follows(&clock, &view, "reread", shows("second"))
        .await;
    std::fs::remove_file(&file).unwrap();
    window
        .follows(&clock, &view, "deleted", |view, cx| {
            let preview = view.file_preview.read(cx);
            preview.stale.is_some()
                && matches!(
                    preview.file_viewer.as_ref().map(|v| &v.content),
                    Some(FileContent::Markdown(shown)) if shown == "second"
                )
        })
        .await;
    std::fs::write(&file, "third").unwrap();
    window
        .follows(&clock, &view, "recreated", |view, cx| {
            view.file_preview.read(cx).stale.is_none() && shows("third")(view, cx)
        })
        .await;
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn reopening_a_file_invalidates_the_previous_refresh_identity(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("notes.md");
    std::fs::write(&file, "current").unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) = scripted_model_fixture(root.path(), &executor, provider);
    let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap(),
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        preview(&view, cx).update(cx, |preview, cx| {
            preview.loaded = Some((file.clone(), 1));
            preview.file_viewer = Some(FileViewer {
                path: file.clone(),
                lines: None,
                content: FileContent::Markdown("old".into()),
            });
            preview.open_confirmed_file(file.clone(), None, window, cx);
            assert!(preview.loaded.is_none());
        });
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
