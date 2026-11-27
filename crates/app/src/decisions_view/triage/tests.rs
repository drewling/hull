use super::*;
use gpui::Focusable as _;

fn unconfirmed_questions(
    count: usize,
) -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    crate::runtime_data::RuntimeProjectData,
) {
    use hull_core::{
        DecisionHopState, DecisionOrigin, DecisionRevision, DecisionRouteHop, Scope, Timestamp,
    };
    use hull_runtime::{AdvanceDecisionRouteInput, CreateDecisionInput, Runtime, Store};

    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let project = hull_core::ProjectId::new();
    store
        .create_project(project, "Inbox", &root.path().canonicalize().unwrap())
        .unwrap();
    let requester = hull_core::SeatId::new();
    store
        .create_seat(project, requester, "Requester", "worker")
        .unwrap();
    // Successful ask_user hooks make questions Ready and hide Ask Hull again.
    for _ in 0..count {
        let (mut snapshot, _) = crate::decisions::test_support::fixture();
        let request = &mut snapshot.request;
        request.scope = hull_core::DecisionScope::Project(Scope::of_project(project));
        request.origin = DecisionOrigin {
            task: None,
            requester,
        };
        let now = Timestamp::now();
        request.route = vec![
            DecisionRouteHop {
                holder: Actor::Seat(requester),
                entered_at: now,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Waiting,
            },
        ];
        let decision = request.id;
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(requester),
                owner: requester,
                request: snapshot.request,
            })
            .unwrap();
        store
            .advance_decision_route(AdvanceDecisionRouteInput {
                decision,
                expected_revision: DecisionRevision::FIRST,
                actor: Actor::Seat(requester),
                owner: Some(requester),
                user_override_reason: None,
            })
            .unwrap();
    }
    drop(store);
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

async fn press_retry_during_history(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<DecisionsView>,
    decision: DecisionId,
    reads: impl Sized,
) {
    let bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        snapshots
            .iter()
            .find(|item| item.label() == Some("Ask Hull again"))
            .expect("Ask Hull again")
            .bounds()
    });
    window.simulate_mouse_down(
        bounds.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    drop(reads);
    window
        .condition(view, |view, _| {
            view.history_for == Some(decision) && !view.history.is_empty()
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let current = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Ask Hull again"))
            .expect("retry still available")
            .bounds();
        assert_eq!(current, bounds, "history must not move the pressed control");
    });
    window.simulate_mouse_up(
        bounds.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    window
        .condition(view, |view, _| {
            view.state.selected().is_some_and(|snapshot| {
                matches!(snapshot.away_triage, Some(AwayTriage::Claimed { .. }))
            })
        })
        .await;
}

fn assert_narrow_scroll(window: &mut gpui::VisualTestContext) {
    let (editor_before, retry) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let bounds = |label| {
            snapshots
                .iter()
                .find(|item| item.label() == Some(label))
                .unwrap()
                .bounds()
        };
        (bounds("Your answer"), bounds("Ask Hull again"))
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(400.), gpui::px(300.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-700.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let editor = snapshots
            .iter()
            .find(|item| item.label() == Some("Your answer"))
            .unwrap();
        let retry_after = snapshots
            .iter()
            .find(|item| item.label() == Some("Ask Hull again"))
            .unwrap();
        assert!(
            editor.bounds().top() < editor_before.top(),
            "wheel brings answer into view"
        );
        assert!(
            editor.bounds().bottom() < retry_after.bounds().top(),
            "answer is not covered by retry"
        );
        assert_eq!(
            retry_after.bounds(),
            retry,
            "retry remains anchored while scrolling"
        );
    });
}

#[gpui::test]
async fn history_arriving_during_retry_click_keeps_controls_and_manual_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, _executor, data) = unconfirmed_questions(2);
    let initial_data = data.clone();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &initial_data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window
        .condition(&view, |view, _| {
            view.state.rows.len() == 2 && !view.history.is_empty()
        })
        .await;
    let first = window.update(|window, cx| {
        let state = view.read(cx);
        let selected = state.state.selected.unwrap();
        let focus = state.focus_handle.clone();
        focus.focus(window, cx);
        selected
    });
    let reads = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    window.simulate_keystrokes("j");
    let decision = window.update(|window, cx| {
        let state = view.read(cx);
        let decision = state.state.selected.unwrap();
        assert_ne!(decision, first, "keyboard selected the other real question");
        assert_eq!(state.history_for, Some(decision));
        assert!(state.history.is_empty(), "history is held before the click");
        state.editor.read(cx).focus_handle(cx).focus(window, cx);
        decision
    });
    window.simulate_input("Keep this manual answer");
    press_retry_during_history(window, &view, decision, reads).await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "Keep this manual answer");
        assert_eq!(
            view.state.selected().unwrap().request.state,
            hull_core::DecisionState::Open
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
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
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
