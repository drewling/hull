use super::*;
use hull_core::{AttemptId, EventCursor, RunId, RunStopReason};
use hull_runtime::{Runtime, ShutdownMode, Store};

#[gpui::test]
fn rejected_run_retry_preserves_exact_request_and_unanswered_draft(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new(
        Store::open(root.path().join("retry.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (snapshot, _) = crate::decisions::test_support::fixture();
    let decision = snapshot.request.id;
    let project = snapshot.request.scope.project();
    let data = crate::runtime_data::bootstrap::test_support::runtime_project_data(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Retry",
    );
    let (view, window) = cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            view.history_task = None;
            view.loop_stop_retry.lookup = None;
            view.state.rows = vec![snapshot];
            view.state.status = InboxStatus::Ready;
            view.state.select(Some(decision));
            view.state.draft = "Keep my answer draft".into();
            view.detail_open = true;
            // A once-observed link whose run is now absent. Runtime must reject it, not answer.
            view.loop_stop_retry.links.insert(
                decision,
                InterruptedRunDecisionLink {
                    decision,
                    run: RunId::new(),
                    attempt: AttemptId::FIRST,
                    reason: RunStopReason::MaxTurns,
                    command_id: CommandId::new(),
                    decision_created_cursor: EventCursor::new(4),
                },
            );
            view.row_focus_handle.focus(window, cx);
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("secondary-shift-r");
    let original = window.update(|_, cx| view.read(cx).loop_stop_retry.requests[&decision].clone());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        executor.block_on(async { tokio::time::sleep(Duration::from_millis(10)).await });
        window.run_until_parked();
        if window.update(|_, cx| view.read(cx).loop_stop_retry.in_flight.is_none()) {
            break;
        }
        assert!(Instant::now() < deadline, "retry did not settle");
    }
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.loop_stop_retry.errors.contains(&decision));
            assert_eq!(view.state.draft, "Keep my answer draft");
            assert!(view.state.pending_answer.is_none());
            view.row_focus_handle.focus(window, cx);
        });
    });
    window.simulate_keystrokes("secondary-shift-r");
    window.update(|_, cx| {
        let state = view.read(cx);
        let retained = &state.loop_stop_retry.requests[&decision];
        assert_eq!(retained.command_id, original.command_id);
        assert_eq!(retained.pin, original.pin);
        assert!(state.state.pending_answer.is_none());
        assert_eq!(state.state.draft, "Keep my answer draft");
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
