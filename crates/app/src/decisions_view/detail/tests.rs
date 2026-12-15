use super::*;
use crate::keymap::KeymapState;
use gpui::Focusable as _;

#[gpui::test]
fn tab_wrap_reveals_the_inbox_requester_after_the_answer_field(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    test_cx.update(|cx| cx.set_global(KeymapState::with_path(root.path().join("keymap.json"))));
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = crate::runtime_data::test_support::create_host_project(&host);
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(442.)));
    window.run_until_parked();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            let option = snapshot.request.response_options[0].clone();
            snapshot
                .request
                .response_options
                .extend(std::iter::repeat_n(option, 5));
            let decision = snapshot.request.id;
            let project = snapshot.request.scope.project().unwrap();
            let requester = snapshot.request.origin.requester;
            view.state
                .seat_names
                .insert((project, requester), ("Reviewer".into(), None));
            view.state.rows = vec![snapshot];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.select(decision, true, window, cx);
        });
        window.draw(cx).clear(cx);
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let answer = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Your answer"))
            .expect("answer field");
        assert_eq!(answer.focused(), Some(true));
        assert!(
            answer.visible() && answer.bounds().bottom() <= gpui::px(442.),
            "focused answer clipped: {:?}",
            answer.bounds()
        );
        let requester = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Open Reviewer"))
            .expect("requester link");
        let viewport = view.read(cx).detail_scroll.bounds();
        assert!(
            requester.bounds().top() < viewport.top(),
            "the requester must require a reveal after answer focus: {:?}, {viewport:?}",
            requester.bounds()
        );
    });
    let mut reached = false;
    for _ in 0..30 {
        window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            if let Some(item) = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Open Reviewer") && item.focused() == Some(true))
            {
                let viewport = view.read(cx).detail_scroll.bounds();
                assert!(
                    item.visible()
                        && item.bounds().top() >= viewport.top()
                        && item.bounds().bottom() <= viewport.bottom(),
                    "focused requester clipped: {:?}, {viewport:?}",
                    item.bounds()
                );
                reached = true;
            }
        });
        if reached {
            break;
        }
    }
    assert!(reached, "Tab reaches requesting seat after answer");
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}
