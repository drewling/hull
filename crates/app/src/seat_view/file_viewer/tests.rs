use super::*;
use crate::seat_view::tests::{SeatViewFocusHarness, catalog::scripted_model_fixture};
use gpui::Modifiers;
use hull_runtime::testing::ScriptedProvider;
use std::sync::Arc;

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
            harness.read(cx).view.clone().update(cx, |view, cx| {
                view.set_active(true, cx);
                view.file_viewer = Some(FileViewer {
                    path: path.clone(),
                    content: file_content(&path, b"not a PNG".to_vec(), window, cx),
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
            let view = harness.read(cx).view.clone();
            view.update(cx, |view, cx| {
                view.set_active(active, cx);
                if replace {
                    view.file_viewer = Some(FileViewer {
                        path: path.clone(),
                        content: file_content(&path, b"also not a PNG".to_vec(), window, cx),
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
fn unsupported_file_secondary_action_uses_the_current_file_without_prompting(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::InputEvent as _;

    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.reset_prompt_builder();
    });
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("Café archive.zip");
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
            let view = harness.read(cx).view.clone();
            view.update(cx, |view, cx| {
                view.file_viewer = Some(FileViewer {
                    path: path.clone(),
                    content: FileContent::Unsupported,
                });
                cx.notify();
            });
            window.draw(cx).clear(cx);
            let snapshots = gpui_kit::base::test_support::snapshots(window);
            #[cfg(windows)]
            {
                assert!(snapshots.iter().any(|item| item.visible() && item.label() == Some("Show in File Explorer")));
                assert!(snapshots.iter().all(|item| !item.visible() || item.label() != Some("Open in default app")));
            }
            let secondary = if cfg!(unix) { "Open in default app" } else { "Copy path" };
            let position = snapshots
                .into_iter()
                .find(|item| item.visible() && item.label() == Some(secondary))
                .expect("mounted secondary action")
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
            #[cfg(not(unix))]
            assert_eq!(
                cx.read_from_clipboard().and_then(|item| item.text()),
                (!stale).then(|| path.to_str().unwrap().to_owned()),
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
        view.update(cx, |view, cx| {
            view.request_file(root.path().join("broken.png"), window, cx);
        });
    });
    window
        .real_condition_for(
            &view,
            std::time::Duration::from_secs(10),
            "image read",
            |view, _| {
                view.file_viewer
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
            |view, _| {
                view.file_viewer.as_ref().is_some_and(|viewer| {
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
    window.simulate_click(retry.center(), Modifiers::default());
    window.real_condition_for(&view, std::time::Duration::from_secs(10), "retry loads file", |view, _| {
        view.file_viewer.as_ref().is_some_and(|viewer| {
            viewer.path == path
                && matches!(&viewer.content, FileContent::Markdown(text) if text == "# Opened\nScratch content")
        })
    }).await;
    window.simulate_resize(gpui::size(px(760.), px(700.)));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.close_file_viewer(window, cx);
            view.open_project_files(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    assert!(window.update(|_, cx| view.read(cx).file_browser_visible()));
    window.simulate_keystrokes("escape");
    window
        .condition(&view, |view, _| view.file_viewer.is_none())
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
