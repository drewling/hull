use super::*;
use gpui::Focusable as _;

fn unconfirmed_questions(
    count: usize,
) -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    crate::runtime_data::RuntimeProjectData,
) {
    use hull_core::Scope;
    use hull_runtime::{Runtime, testing::seed_inbox_questions};

    let root = tempfile::tempdir().unwrap();
    let project = hull_core::ProjectId::new();
    let requester = hull_core::SeatId::new();
    let project_root = root.path().canonicalize().unwrap();
    // Successful ask_user hooks make questions Ready and hide Ask Hull again.
    let requests = (0..count).map(|_| {
        let (snapshot, _) = crate::decisions::test_support::fixture();
        let mut request = snapshot.request;
        request.scope = hull_core::DecisionScope::Project(Scope::of_project(project));
        request.origin.requester = requester;
        request
    });
    seed_inbox_questions(
        &root,
        &[(project, "Inbox", &project_root)],
        &[(project, requester, "Requester")],
        requests,
    )
    .unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Inbox",
    );
    (root, executor, data)
}

fn assert_narrow_scroll(window: &mut gpui::VisualTestContext) {
    let editor_before = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Your answer"))
            .unwrap()
            .bounds()
    });
    let warning_before = window.debug_bounds("ask-hull-again-warning").unwrap();
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(400.), gpui::px(300.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-700.))),
        ..Default::default()
    });
    let editor_after = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Your answer"))
            .unwrap()
            .bounds()
    });
    let warning_after = window.debug_bounds("ask-hull-again-warning").unwrap();
    assert!(
        editor_after.top() < editor_before.top(),
        "wheel brings answer into view"
    );
    assert!(
        editor_after.bottom() < warning_after.top(),
        "answer is not covered by the retry warning"
    );
    assert!(
        warning_after.top() < warning_before.top(),
        "retry warning scrolls with the compact detail"
    );
}

#[gpui::test]
async fn triage_retry_returns_after_toast_without_hiding_another_question(
    cx: &mut gpui::TestAppContext,
) {
    use crate::toast_stack::ToastWindowExt as _;
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, _executor, data) = unconfirmed_questions(2);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            DecisionsView::new(
                &data,
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(px(1280.), px(900.)));
    window
        .condition(&view, |view, _| view.state.rows.len() == 2)
        .await;
    let (first, second) = window.update(|window, cx| {
        let ids = view.update(cx, |view, cx| {
            let first = view.state.rows[0].request.id;
            let second = view.state.rows[1].request.id;
            view.state.select(Some(first));
            view.triage_retry_error = Some((first, view.state.rows[0].request.revision));
            cx.notify();
            (first, second)
        });
        super::super::retry_toast(window, cx, view.downgrade(), TRIAGE_ERROR, |_, _, _| {});
        window.draw(cx).clear(cx);
        ids
    });
    window.update(|window, cx| {
        assert!(window.has_toast1::<DecisionsView>(TRIAGE_ERROR, cx));
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.starts_with("Ask Hull again.")))
        );
        view.update(cx, |view, cx| {
            view.state.select(Some(second));
            cx.notify();
        });
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.starts_with("Ask Hull again.")))
        );
        view.update(cx, |view, cx| {
            view.state.select(Some(first));
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    assert!(window.debug_bounds("ask-hull-again-warning").is_some());
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(!window.has_toast1::<DecisionsView>(TRIAGE_ERROR, cx));
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.starts_with("Ask Hull again.")))
        );
    });
}

#[gpui::test]
async fn narrow_detail_scroll_reaches_manual_answer_with_retry_visible(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, _executor, data) = unconfirmed_questions(1);
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(360.)));
    window
        .condition(&view, |view, _| {
            view.state.can_answer() && !view.history.is_empty()
        })
        .await;
    window.update(|window, cx| view.read(cx).row_focus_handle.clone().focus(window, cx));
    window.simulate_keystrokes("enter");
    assert_narrow_scroll(window);
    let mut focused = false;
    for _ in 0..10 {
        focused = window.update(|window, cx| {
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        });
        if focused {
            break;
        }
        window.simulate_keystrokes("tab");
    }
    assert!(focused, "manual answer must be reachable by Tab");
    window.simulate_input("Manual answer remains available");
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "Manual answer remains available"
        )
    });
}
