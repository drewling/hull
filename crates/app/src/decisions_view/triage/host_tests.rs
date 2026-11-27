use super::*;
use gpui::Focusable as _;
use hull_core::{Actor, DecisionScope};
use hull_runtime::{CreateDecisionInput, Runtime, Store};

fn answer_host_question(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<DecisionsView>,
    decision: DecisionId,
) {
    let group = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Hull is handling 1, collapsed"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(group, gpui::Modifiers::default());
    let row = window
        .debug_bounds("inbox-handling-row")
        .expect("host question row");
    window.simulate_click(row.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        assert_eq!(view.read(cx).state.selected, Some(decision));
        assert!(view.read(cx).state.can_answer());
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Ask Hull again"))
        );
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    window.simulate_input("A manual host answer");
    let answer = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Answer"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(answer, gpui::Modifiers::default());
}

#[gpui::test]
async fn host_seat_held_question_allows_manual_answer_but_not_retry(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let hull = store.hull_seat_id();
    let (mut snapshot, _) = crate::decisions::test_support::fixture();
    snapshot.request.scope = DecisionScope::Host;
    snapshot.request.origin.requester = hull;
    snapshot.request.route[0].holder = Actor::Seat(hull);
    snapshot.request.response_options[0].constraints =
        vec![hull_core::DecisionConstraint::AllowedValues(vec![
            hull_core::DecisionValue::Text("A manual host answer".into()),
        ])];
    let decision = snapshot.request.id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(hull),
            owner: hull,
            request: snapshot.request,
        })
        .unwrap();
    drop(store);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let data = crate::runtime_data::test_support::host_without_projects(
        runtime.clone(),
        executor.handle().clone(),
    );
    let view_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let view_for_window = view_slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            DecisionsView::new_host(
                data.clone(),
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                None,
                window,
                cx,
            )
        });
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Inbox view");
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window
        .condition(&view, |view, _| {
            view.state
                .handling_rows
                .iter()
                .any(|row| row.request.id == decision)
        })
        .await;
    answer_host_question(window, &view, decision);
    window
        .condition(&view, |view, _| {
            view.submitted_decisions.contains_key(&decision) && !view.state.answer_in_flight
        })
        .await;
    let context = hull_runtime::DecisionReadContext::for_local_user_including_host(Vec::new());
    let record = executor
        .block_on(runtime.get_decision(&context, None, decision))
        .unwrap()
        .unwrap();
    assert_eq!(
        record.snapshot.request.state,
        hull_core::DecisionState::Answered
    );
}
