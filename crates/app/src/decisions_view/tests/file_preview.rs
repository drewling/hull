use super::*;

/// Waits on the real file read and opening animation until the rendered file content is beside it.
#[expect(
    clippy::disallowed_methods,
    reason = "The file read runs on Runtime's worker thread, not the GPUI test clock."
)]
fn wait_for_opened_file(
    window: &mut gpui::VisualTestContext,
) -> (gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        if window.debug_bounds("file-viewer").is_some()
            && window.debug_bounds("file-viewer-loading").is_none()
        {
            window
                .executor()
                .advance_clock(crate::interaction_motion::smooth().0);
            window.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
            if let (Some(viewer), Some(content), Some(detail)) = (
                window.debug_bounds("file-viewer"),
                window.debug_bounds("file-viewer-content"),
                window.debug_bounds("inbox-detail-question"),
            ) {
                assert!(
                    content.size.width > gpui::px(0.),
                    "the file content is rendered"
                );
                return (viewer, detail);
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out opening the file"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[gpui::test]
async fn a_question_file_opens_beside_it_and_closing_keeps_the_answer(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::default());
        cx.bind_keys([gpui::KeyBinding::new(
            "escape",
            crate::decisions_view::CloseInboxDetail,
            Some("Inbox && detail_open == true && !Input"),
        )]);
    });
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = crate::runtime_data::test_support::create_host_project(&host);
    let project = data.project();
    let requester = SeatId::new();
    data.host_data()
        .submit_project_command(move |runtime| async move {
            runtime
                .create_seat(project, requester, "Reviewer".into(), "reviewer".into())
                .await
        })
        .await
        .unwrap();
    let notes = std::fs::canonicalize(root.path())
        .unwrap()
        .join("test-project/release-notes.md");
    std::fs::write(&notes, "# Release notes").unwrap();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    window.simulate_resize(gpui::size(gpui::px(1150.), gpui::px(800.)));
    window.run_until_parked();
    let decision = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            snapshot.request.origin.requester = requester;
            snapshot.request.scope = hull_core::DecisionScope::Project(
                hull_core::Scope::new(project, None, None).unwrap(),
            );
            snapshot.request.review_links = vec![hull_core::ReviewLink::ProjectFile {
                label: "release-notes.md".into(),
                target: hull_core::ProjectRelativePath::new("release-notes.md").unwrap(),
            }];
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.select(decision, true, window, cx);
            decision
        })
    });
    window.update(|window, cx| {
        let editor = view.read(cx).editor.read(cx).focus_handle(cx);
        editor.focus(window, cx);
    });
    window.simulate_input("Ready once the install steps are checked.");
    let draft_kept = |view: &DecisionsView, cx: &gpui::App| {
        view.state.selected == Some(decision)
            && view.detail_open
            && view.editor.read(cx).value() == "Ready once the install steps are checked."
    };

    for close in ["Close file", "escape"] {
        window.update(|window, cx| window.draw(cx).clear(cx));
        let link = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == Some("release-notes.md"))
                .expect("the project file link is a visible button")
                .bounds()
        });
        window.simulate_click(link.center(), gpui::Modifiers::default());
        let (viewer, detail) = wait_for_opened_file(window);
        assert!(detail.right() <= viewer.left(), "{detail:?} {viewer:?}");
        assert!(
            viewer.right() <= gpui::px(1150.),
            "the file fits the window: {viewer:?}"
        );
        window.update(|window, cx| {
            assert!(
                !gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| item.label() == Some("Couldn’t open this file.")),
                "the linked file opens"
            );
            assert!(draft_kept(view.read(cx), cx));
        });
        if close == "escape" {
            window.simulate_keystrokes("escape");
        } else {
            let button = window.update(|window, _| {
                gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .find(|item| item.visible() && item.label() == Some(close))
                    .expect("close button")
                    .bounds()
            });
            window.simulate_click(button.center(), gpui::Modifiers::default());
        }
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let view = view.read(cx);
            assert!(
                !view.file_preview.read(cx).is_open(),
                "{close} closes the file"
            );
            assert!(
                draft_kept(view, cx),
                "{close} keeps the question and its draft"
            );
        });
    }
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}
