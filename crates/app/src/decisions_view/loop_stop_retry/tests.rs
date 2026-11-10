use super::*;
use crate::runtime_data::ProjectLoadError;
use hull_core::{EventCursor, RunId, RunStopReason};
use hull_runtime::{Runtime, ShutdownMode, Store};

#[gpui::test]
fn rejected_run_retry_preserves_exact_request_and_unanswered_draft(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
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
    let data =
        RuntimeProjectData::for_test(runtime.clone(), executor.handle().clone(), project, "Retry");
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
                    attempt: AttemptId::new(),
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
            assert!(view.loop_stop_retry.submission_errors.contains(&decision));
            assert_eq!(view.state.draft, "Keep my answer draft");
            assert!(view.state.pending_answer.is_none());
            view.loop_stop_retry.links.remove(&decision);
            view.loop_stop_retry.lookup_for = Some(decision);
            view.finish_loop_stop_retry_lookup(decision, Err(ProjectLoadError::Busy), cx);
            assert!(view.loop_stop_retry.lookup_errors.contains(&decision));
            assert!(view.can_retry_stopped_run());
            let retained = &view.loop_stop_retry.requests[&decision];
            assert_eq!(retained.command_id, original.command_id);
            assert_eq!(retained.attempt, original.attempt);
            assert_eq!(retained.pin, original.pin);
            view.row_focus_handle.focus(window, cx);
        });
    });
    window.simulate_keystrokes("secondary-shift-r");
    window.update(|_, cx| {
        let state = view.read(cx);
        let retained = &state.loop_stop_retry.requests[&decision];
        assert_eq!(retained.command_id, original.command_id);
        assert_eq!(retained.attempt, original.attempt);
        assert_eq!(retained.pin, original.pin);
        assert!(state.state.pending_answer.is_none());
        assert_eq!(state.state.draft, "Keep my answer draft");
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
