use super::*;

#[gpui::test]
fn compact_back_reveals_the_selected_question(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().expect("scratch data");
    let runtime = hull_runtime::Runtime::new(
        hull_runtime::Store::open(root.path().join("inbox.sqlite")).expect("store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("runtime");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("executor");
    let project = ProjectId::new();
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Scroll test",
    );
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });
    window.simulate_resize(gpui::size(px(800.), px(450.)));
    let selected = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            view.state.status = InboxStatus::Ready;
            view.state.rows = (0..20)
                .map(|_| crate::decisions::test_support::fixture().0)
                .collect();
            let selected = view.state.rows.last().expect("question").request.id;
            view.select(selected, true, window, cx);
            selected
        })
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| {
            assert!(view.detail_open);
            view.dispatch_inbox_action(InboxKeyAction::CloseDetail, window, cx);
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(!view.detail_open);
        assert_eq!(view.state.selected, Some(selected));
        assert!(
            view.list_scroll.offset().y < px(0.),
            "selected row must be scrolled into view"
        );
    });
}
