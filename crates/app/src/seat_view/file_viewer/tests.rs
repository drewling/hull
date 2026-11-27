use super::*;
use crate::seat_view::tests::{SeatViewFocusHarness, catalog::scripted_model_fixture};
use gpui::Modifiers;
use hull_runtime::testing::ScriptedProvider;
use std::sync::Arc;

#[gpui::test]
async fn narrow_unsupported_file_keeps_both_actions_reachable_with_a_long_path(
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
                    viewer.path == path && matches!(viewer.content, FileContent::Error)
                })
            },
        )
        .await;
    std::fs::write(&path, "# Opened\nScratch content").unwrap();
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .expect("file error offers Retry")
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
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("escape");
    window
        .condition(&view, |view, _| view.file_viewer.is_none())
        .await;
    window.run_until_parked();
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "Keep this draft");
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
