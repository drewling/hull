use super::*;
use crate::seat_view::tests::{SeatViewFocusHarness, catalog::scripted_model_fixture};
use gpui::Modifiers;
use hull_runtime::testing::ScriptedProvider;
use std::sync::Arc;

#[gpui::test]
fn document_section_gap_preserves_paragraphs_and_first_heading(cx: &mut gpui::TestAppContext) {
    use gpui::Render;

    struct SectionGapRoot;
    impl Render for SectionGapRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let document = "# Title\n\nFirst paragraph.\n\n## Section\n\nSecond paragraph.";
            let paragraphs = "First paragraph.\n\nSecond paragraph.";
            div().flex().items_start().children(
                [
                    ("document-default", document, false),
                    ("document-spaced", document, true),
                    ("paragraphs-default", paragraphs, false),
                    ("paragraphs-spaced", paragraphs, true),
                    ("first-default", "# Title", false),
                    ("first-spaced", "# Title", true),
                ]
                .into_iter()
                .map(|(id, text, spaced)| {
                    let style = if spaced {
                        TextViewStyle::default().with_section_gap(px(64.))
                    } else {
                        TextViewStyle::default()
                    };
                    div()
                        .w(px(250.))
                        .debug_selector(move || id.into())
                        .child(TextView::markdown(id, text).style(style))
                }),
            )
        }
    }

    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|_, _| SectionGapRoot);
    window.update(|window, cx| window.draw(cx).clear(cx));
    let mut height = |id| window.debug_bounds(id).unwrap().size.height;
    assert!(height("document-spaced") > height("document-default"));
    assert_eq!(height("paragraphs-spaced"), height("paragraphs-default"));
    assert_eq!(height("first-spaced"), height("first-default"));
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
fn stale_unsupported_file_open_does_not_prompt(cx: &mut gpui::TestAppContext) {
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
            let view = harness.read(cx).view.clone();
            view.update(cx, |view, cx| {
                view.file_viewer = Some(FileViewer {
                    path: path.clone(),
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
        if !stale {
            let (question, destination) =
                window.pending_prompt().expect("current action still asks");
            assert_eq!(question, "Open this file in its default app?");
            assert_eq!(destination, path.to_str().unwrap());
        }
        let prompted = window.has_pending_prompt();
        if prompted {
            window.simulate_prompt_answer("Cancel");
        }
        assert_eq!(
            prompted, !stale,
            "only current Viewer may ask to open externally"
        );
    }
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn retained_retry_requires_the_displayed_viewer_failure(cx: &mut gpui::TestAppContext) {
    use gpui::InputEvent as _;

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("missing.md");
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
    for (painted_resolution, live_resolution, active, replace) in [
        (false, true, true, true),
        (true, false, true, true),
        (false, false, false, false),
        (true, true, true, true),
        (false, false, true, true),
        (true, true, true, false),
        (false, false, true, false),
    ] {
        window.update(|window, cx| {
            let view = harness.read(cx).view.clone();
            let failure = |resolution| FileViewer {
                path: path.clone(),
                content: if resolution {
                    FileContent::ResolutionError(Arc::new(()))
                } else {
                    FileContent::Error(Arc::new(()))
                },
            };
            view.update(cx, |view, cx| {
                view.set_active(true, cx);
                view.file_viewer = Some(failure(painted_resolution));
                cx.notify();
            });
            window.draw(cx).clear(cx);
            let position = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == Some("Retry"))
                .expect("mounted Viewer Retry")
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
            view.update(cx, |view, cx| {
                view.set_active(active, cx);
                if replace {
                    view.file_viewer = Some(failure(live_resolution));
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
                    view.file_request_task.is_some(),
                    admitted && live_resolution,
                    "only a live resolution Retry may request resolution"
                );
                assert_eq!(
                    view.file_viewer_task.is_some(),
                    admitted && !live_resolution,
                    "only a live read Retry may start a read"
                );
                if !admitted {
                    assert_eq!(window.focused(cx), focus);
                }
                drop(view.file_request_task.take());
                drop(view.file_viewer_task.take());
            });
        });
    }
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "One mounted read from Loading to content."
)]
async fn held_file_read_centers_loading_until_content_arrives(cx: &mut gpui::TestAppContext) {
    use crate::test_wait::RealCondition as _;
    use std::{sync::mpsc, time::Duration};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("opening.md");
    let content = "# Finished opening";
    std::fs::write(&path, content).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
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
    window.simulate_resize(gpui::size(px(760.), px(700.)));

    // An absolute path resolves without Store work; only the read needs the blocking worker.
    let timeout = Duration::from_secs(10);
    let (entered, blocked) = mpsc::channel();
    let (release, wait) = mpsc::channel::<()>();
    let worker = executor.spawn_blocking(move || {
        entered.send(()).unwrap();
        let _released = wait.recv();
    });
    blocked.recv_timeout(timeout).unwrap();
    window.update(|_, cx| {
        view.read(cx).transcript.clone().update(cx, |_, cx| {
            cx.emit(crate::transcript::TranscriptEvent::OpenFileRequested {
                target,
                path: path.clone(),
            });
        });
    });
    window
        .real_condition_for(&view, timeout, "held read shows Loading", |view, _| {
            view.file_viewer.as_ref().is_some_and(|viewer| {
                viewer.path == path && matches!(viewer.content, FileContent::Loading)
            })
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.visible() && item.label() == Some("Retry"))
        );
    });
    let body = window
        .debug_bounds("file-viewer-content")
        .expect("reading body");
    let row = window
        .debug_bounds("file-viewer-loading")
        .expect("loading row");
    let label = window
        .debug_bounds("file-viewer-loading-label")
        .expect("opening label");
    // The loading row fills the available width. Its content starts one spinner and gap before the label.
    let group_center_x = (label.left() - px(ICON_SIZE + spacing::XS) + label.right()) / 2.;
    assert!(
        (group_center_x - body.center().x).abs() <= px(1.),
        "loading group is horizontally centered"
    );
    assert!(
        (row.center().y - body.center().y).abs() <= px(1.),
        "loading group is vertically centered"
    );

    release.send(()).unwrap();
    executor.block_on(worker).unwrap();
    window
        .real_condition_for(&view, timeout, "released read shows content", |view, _| {
            view.file_viewer.as_ref().is_some_and(|viewer| {
                viewer.path == path
                    && matches!(&viewer.content, FileContent::Markdown(text) if text == content)
            })
        })
        .await;
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn viewer_highlights_small_source_and_keeps_large_and_plain_files_readable(
    cx: &mut gpui::TestAppContext,
) {
    use crate::test_wait::RealCondition as _;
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
    for (name, text, expected_language) in [
        (
            "small.RS",
            "fn main() { println!(\"hello\"); }\n".to_owned(),
            "rust",
        ),
        (
            "large.rs",
            "x".repeat(gpui_component::text::MAX_CODE_BLOCK_HIGHLIGHT_BYTES + 1),
            "",
        ),
        (
            "plain.txt",
            "fn main() { not highlighted }\n".to_owned(),
            "",
        ),
    ] {
        let path = root.path().join(name);
        std::fs::write(&path, &text).unwrap();
        window.update(|_, cx| {
            view.read(cx).transcript.clone().update(cx, |_, cx| {
                cx.emit(crate::transcript::TranscriptEvent::OpenFileRequested {
                    target,
                    path: path.clone(),
                });
            });
        });
        window
            .real_condition(&view, "source file loaded", |view, _| {
                view.file_viewer.as_ref().is_some_and(|viewer| {
                    viewer.path == path && matches!(viewer.content, FileContent::Source(_))
                })
            })
            .await;
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let FileContent::Source(editor) = &view.read(cx).file_viewer.as_ref().unwrap().content
            else {
                panic!("source content");
            };
            assert_eq!(editor.read(cx).value().as_ref(), text);
            assert_eq!(
                editor.read(cx).language_name().as_ref(),
                expected_language,
                "{name}"
            );
        });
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
async fn narrow_viewer_keeps_file_actions_and_header_controls_reachable(
    cx: &mut gpui::TestAppContext,
) {
    use crate::test_wait::RealCondition as _;
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let parent = "nested-project-folder/".repeat(8);
    let path = format!("{parent}report.zip");
    std::fs::create_dir_all(root.path().join(parent)).unwrap();
    std::fs::write(root.path().join(&path), b"PK\x05\x06").unwrap();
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
    window.simulate_resize(gpui::size(px(760.), px(480.)));
    window.update(|_, cx| {
        let transcript = view.read(cx).transcript.clone();
        transcript.update(cx, |_, cx| {
            cx.emit(crate::transcript::TranscriptEvent::OpenFileRequested {
                target,
                path: path.into(),
            });
        });
    });
    window
        .real_condition_for(
            &view,
            std::time::Duration::from_secs(10),
            "unsupported archive shown",
            |view, _| {
                view.file_viewer
                    .as_ref()
                    .is_some_and(|viewer| matches!(viewer.content, FileContent::Unsupported))
            },
        )
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        for action in ["Open in default app", "Reveal in Finder"] {
            assert!(
                snapshots.iter().any(|item| {
                    item.label() == Some(action)
                        && item.visible()
                        && item.bounds().right() <= window.viewport_size().width
                }),
                "{action} must be fully reachable at narrow width"
            );
        }
    });
    let click_header = |window: &mut gpui::VisualTestContext, id: &'static str| {
        let bounds = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|item| {
                    item.path().last() == Some(&gpui::ElementId::from(id)) && item.visible()
                })
                .unwrap_or_else(|| panic!("missing viewer control {id}"))
                .bounds()
        });
        window.simulate_click(bounds.center(), Modifiers::default());
    };
    for visible in [true, false] {
        click_header(window, "toggle-project-file-tree");
        window.update(|_, cx| {
            let view = view.read(cx);
            assert_eq!(view.file_browser_visible(), visible);
            assert!(
                view.file_viewer
                    .as_ref()
                    .is_some_and(|viewer| { matches!(viewer.content, FileContent::Unsupported) })
            );
        });
    }
    click_header(window, "close-file-viewer");
    window.update(|_, cx| assert!(view.read(cx).file_viewer.is_none()));
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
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
    assert_eq!(message.size.height, px(17.));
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
    window.update(|_, cx| {
        let transcript = view.read(cx).transcript.clone();
        transcript.update(cx, |_, cx| {
            cx.emit(crate::transcript::TranscriptEvent::OpenFileRequested {
                target,
                path: "later.md".into(),
            });
        });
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
