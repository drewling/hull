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
            let view = harness.read(cx).view.clone();
            view.update(cx, |view, cx| {
                view.set_active(active, cx);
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
            let view = harness.read(cx).view.clone();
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
        view.update(cx, |view, cx| {
            view.request_file(root.path().join("broken.png"), None, window, cx);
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
        harness.read(cx).view.clone().update(cx, |view, cx| {
            view.set_active(true, cx);
            view.file_viewer = Some(FileViewer {
                path: path.clone(),
                lines: Some(120..=122),
                content: file_content(&path, source.into_bytes(), Some(120..=122), window, cx),
            });
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let view = harness.read(cx).view.clone();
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
    let shows_page = |view: &SeatView, page: usize| {
        view.file_viewer.as_ref().is_some_and(|viewer| {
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
            |view, _| shows_page(view, 1),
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
            |view, _| shows_page(view, 2),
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
            |view, _| shows_page(view, 3),
        )
        .await;
    window.simulate_keystrokes("right");
    assert!(
        window.update(|_, cx| shows_page(view.read(cx), 3)),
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
        assert!(shows_page(view, 3), "composer keys do not turn pages");
        assert!(view.editor.focus_handle(cx).is_focused(window));
        assert_eq!(view.editor.read(cx).value(), "Page two looks right");
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn file_viewer_names_the_folder_within_the_project(cx: &mut gpui::TestAppContext) {
    use crate::test_wait::RealCondition as _;
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let project = std::fs::canonicalize(root.path()).unwrap();
    std::fs::create_dir_all(project.join("proofs/drafts")).unwrap();
    for file in ["proofs/drafts/guide.md", "notes.md"] {
        std::fs::write(project.join(file), "# Notes\n").unwrap();
    }
    let outside = tempfile::tempdir().unwrap();
    let outside = std::fs::canonicalize(outside.path()).unwrap();
    std::fs::write(outside.join("elsewhere.md"), "# Elsewhere\n").unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) = scripted_model_fixture(root.path(), &executor, provider);
    let project_name = data.project_name().to_owned();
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
    let outside_link = outside.join("elsewhere.md");
    for (link, subtitle) in [
        ("proofs/drafts/guide.md", "proofs/drafts".to_owned()),
        ("notes.md", project_name),
        (
            outside_link.to_str().unwrap(),
            outside.to_string_lossy().into_owned(),
        ),
    ] {
        window.update(|window, cx| {
            let transcript = view.read(cx).transcript.downgrade();
            crate::transcript::links::open_link(&transcript, link, None, window, cx);
        });
        let name = std::path::Path::new(link).file_name().unwrap().to_owned();
        window
            .real_condition_for(
                &view,
                std::time::Duration::from_secs(10),
                "file opens",
                |view, _| {
                    view.file_viewer.as_ref().is_some_and(|viewer| {
                        viewer.path.file_name() == Some(&name)
                            && matches!(viewer.content, FileContent::Markdown(_))
                    })
                },
            )
            .await;
        window.update(|_, cx| {
            let view = view.read(cx);
            let viewer = view.file_viewer.as_ref().unwrap();
            assert_eq!(view.file_viewer_subtitle(viewer), subtitle, "{link}");
        });
    }
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn widening_the_window_brings_the_chat_back_beside_a_wide_source_file(
    cx: &mut gpui::TestAppContext,
) {
    use crate::test_wait::RealCondition as _;
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("wide.rs"),
        format!("// {}\n", "x".repeat(3000)),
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
        view.update(cx, |view, cx| {
            view.request_file(root.path().join("wide.rs"), None, window, cx);
        });
    });
    window
        .real_condition_for(
            &view,
            std::time::Duration::from_secs(10),
            "source read",
            |view, _| {
                view.file_viewer
                    .as_ref()
                    .is_some_and(|viewer| matches!(viewer.content, FileContent::Source(_)))
            },
        )
        .await;
    let chat = |window: &mut gpui::VisualTestContext, width: f32| {
        window.simulate_resize(gpui::size(px(width), px(800.)));
        for _ in 0..4 {
            window.update(|window, cx| window.draw(cx).clear(cx));
        }
        window.debug_bounds("seat-chat-pane").map(|b| b.size.width)
    };
    assert!(chat(window, 1280.).is_some(), "split at 1280");
    assert_eq!(chat(window, 900.), None, "viewer alone at 900");
    let widened = chat(window, 1010.);
    assert!(
        widened.is_some_and(|w| w >= px(crate::components::CHAT_PANE_MIN_WIDTH)),
        "split again at 1010: {widened:?}"
    );
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
