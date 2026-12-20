use super::*;
use crate::seat_view::SeatView;
use crate::seat_view::tests::{SeatViewFocusHarness, catalog::scripted_model_fixture};
use gpui::Modifiers;
use hull_runtime::testing::ScriptedProvider;
use std::sync::Arc;

#[test]
fn text_page_line_ranges_do_not_invent_a_trailing_line() {
    assert_eq!(text_page_line_count(b"one"), 1);
    assert_eq!(text_page_line_count(b"one\ntwo"), 2);
    assert_eq!(text_page_line_count(b"one\ntwo\n"), 2);
}

#[test]
fn cited_ranges_keep_their_visible_overlap_across_chunks() {
    assert_eq!(cited_lines_in_page(&(3..=8), 1, 4), Some(3..=4));
    assert_eq!(cited_lines_in_page(&(3..=8), 5, 7), Some(1..=3));
    assert_eq!(cited_lines_in_page(&(3..=8), 9, 12), None);
}

fn preview(view: &gpui::Entity<SeatView>, cx: &gpui::App) -> gpui::Entity<FilePreview> {
    view.read(cx).file_preview.clone()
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
                    saved_evidence: false,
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
                        saved_evidence: false,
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
        let link = path.to_str().unwrap();
        crate::transcript::links::open_link(&transcript, link, None, window, cx);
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
                        viewer.path == path
                            && matches!(&viewer.content, FileContent::Error(reason)
                                if reason.contains("ask it for the full path"))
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
    window.update(|window, cx| {
        view.update(cx, |seat, cx| {
            seat.file_preview.update(cx, |panel, cx| {
                panel.open_project_files(window, cx);
                assert!(panel.is_open());
                panel.request_file(path, None, window, cx);
            });
            seat.set_active(false, cx);
            seat.set_active(true, cx);
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let panel = view.read(cx).file_preview.read(cx);
        assert!(!panel.is_open());
        assert!(panel.file_request_task.is_none());
        assert_eq!(view.read(cx).editor.read(cx).value(), "Keep this draft");
    });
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
                saved_evidence: false,
            });
            preview.open_confirmed_file(file.clone(), None, window, cx);
            assert!(preview.loaded.is_none());
        });
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
