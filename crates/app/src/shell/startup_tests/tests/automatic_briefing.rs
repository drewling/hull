use crate::away::{AwayEvent, AwayView};
use gpui::AppContext as _;
use hull_core::{
    AwayInterval, AwayIntervalEnd, AwayIntervalId, AwayPolicyRevision, BriefingItem, BriefingKind,
    DecisionId, Timestamp,
};
use std::{cell::RefCell, rc::Rc};

const QUESTION: &str = "May I archive the completed task?";
const ANSWER: &str = "Yes, archive it.";
const BASIS: &str = "The task is complete and has no remaining dependencies.";

#[gpui::test]
fn keyboard_focus_reveals_briefing_decisions(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let mut fixture = AwayView::default();
    fixture.interval = Some(AwayInterval {
        id: AwayIntervalId::new(),
        policy_revision: AwayPolicyRevision::FIRST,
        started_at: Timestamp::now(),
        ended: None,
    });
    fixture.items = (0..8)
        .map(|index| BriefingItem {
            id: format!("decision-{index}"),
            occurred_at: Timestamp::now(),
            project: None,
            kind: BriefingKind::Waiting,
            task: None,
            decision: Some(DecisionId::new()),
            run: None,
            seat: None,
            summary: Some(format!("Question {index}")),
            detail: None,
            reason: None,
            evidence: Vec::new(),
        })
        .collect();
    let (_view, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|_| fixture);
        gpui_kit::base::Root::new(view, window, cx)
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        for _ in 0..9 {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        }
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let row = snapshots
            .iter()
            .find(|item| item.label() == Some("Question 7"))
            .expect("focused decision row");
        assert!(
            row.bounds().bottom() <= gpui::px(480.),
            "focused decision row clipped: {:?}",
            row.bounds()
        );
        let focused = snapshots
            .into_iter()
            .find(|item| item.focused() == Some(true) && item.label() == Some("Open decision"))
            .expect("decision action focused");
        assert!(
            focused.visible() && focused.bounds().bottom() <= gpui::px(480.),
            "focused decision must be visible: {:?}",
            focused.bounds()
        );
    });
}

#[gpui::test]
fn tab_wrap_reveals_done_after_many_briefing_updates(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let mut fixture = AwayView::default();
    fixture.interval = Some(AwayInterval {
        id: AwayIntervalId::new(),
        policy_revision: AwayPolicyRevision::FIRST,
        started_at: Timestamp::now(),
        ended: None,
    });
    let final_decision = DecisionId::new();
    fixture.items = (0..12)
        .map(|index| BriefingItem {
            id: format!("update-{index}"),
            occurred_at: Timestamp::now(),
            project: None,
            kind: BriefingKind::DecisionAnswered,
            task: None,
            decision: Some(if index == 11 {
                final_decision
            } else {
                DecisionId::new()
            }),
            run: None,
            seat: None,
            summary: Some(format!("Update {index}")),
            detail: None,
            reason: None,
            evidence: Vec::new(),
        })
        .collect();
    let opened = Rc::new(RefCell::new(None));
    let dismissed = Rc::new(std::cell::Cell::new(false));
    let subscription = Rc::new(RefCell::new(None));
    let (_view, window) = cx.add_window_view({
        let opened = opened.clone();
        let dismissed = dismissed.clone();
        let subscription = subscription.clone();
        move |window, cx| {
            let view = cx.new(|_| fixture);
            *subscription.borrow_mut() = Some(cx.subscribe(
                &view,
                move |_, _, event: &AwayEvent, _| match event {
                    AwayEvent::OpenDecision { decision, .. } => {
                        *opened.borrow_mut() = Some(*decision)
                    }
                    AwayEvent::Dismissed => dismissed.set(true),
                    _ => {}
                },
            ));
            gpui_kit::base::Root::new(view, window, cx)
        }
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    let open = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        for _ in 0..13 {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        }
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Open decision") && item.focused() == Some(true))
            .expect("last update action focused")
            .bounds()
    });
    assert!(
        opened.borrow().is_none(),
        "focusing must not open a decision"
    );
    window.simulate_click(open.center(), gpui::Modifiers::default());
    assert_eq!(*opened.borrow(), Some(final_decision));
    let done = window.update(|window, cx| {
        window.focus_next(cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Done") && item.focused() == Some(true))
            .expect("Tab wraps to Done")
            .bounds()
    });
    assert!(
        done.top() >= gpui::px(0.) && done.bottom() <= gpui::px(480.),
        "focused Done outside viewport: {done:?}"
    );
    assert!(!dismissed.get(), "focusing must not dismiss the briefing");
    window.simulate_click(done.center(), gpui::Modifiers::default());
    assert!(dismissed.get(), "Done dismisses the briefing");
}

#[gpui::test]
fn answered_decision_briefing_opens_its_target(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let decision = DecisionId::new();
    // Renderer-only fixture; this does not exercise Runtime persistence.
    let mut fixture = AwayView::default();
    fixture.interval = Some(AwayInterval {
        id: AwayIntervalId::new(),
        policy_revision: AwayPolicyRevision::FIRST,
        started_at: Timestamp::now(),
        ended: Some(AwayIntervalEnd {
            returned_at: Timestamp::now(),
            policy_revision: AwayPolicyRevision::FIRST,
        }),
    });
    fixture.items = vec![BriefingItem {
        id: "answered-decision".to_owned(),
        occurred_at: Timestamp::now(),
        project: None,
        kind: BriefingKind::DecisionAnswered,
        task: None,
        decision: Some(decision),
        run: None,
        seat: None,
        summary: Some(QUESTION.to_owned()),
        detail: Some(ANSWER.to_owned()),
        reason: Some(BASIS.to_owned()),
        evidence: Vec::new(),
    }];
    let opened = Rc::new(RefCell::new(None::<DecisionId>));
    let subscription = Rc::new(RefCell::new(None));
    let (_view, window) = cx.add_window_view({
        let opened = opened.clone();
        let subscription = subscription.clone();
        move |window, cx| {
            let view = cx.new(|_| fixture);
            *subscription.borrow_mut() =
                Some(cx.subscribe(&view, move |_, _, event: &AwayEvent, _| {
                    if let AwayEvent::OpenDecision {
                        project,
                        decision: target,
                    } = event
                    {
                        assert_eq!(*project, None);
                        *opened.borrow_mut() = Some(*target);
                    }
                }));
            gpui_kit::base::Root::new(view, window, cx)
        }
    });

    let snapshots = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
    });
    // Accessibility snapshots expose names, not all static text rendered by the view.
    let open = snapshots
        .iter()
        .find(|snapshot| snapshot.label() == Some("Open decision"))
        .expect("decision action is rendered")
        .bounds();
    window.simulate_click(open.center(), gpui::Modifiers::default());
    assert_eq!(*opened.borrow(), Some(decision));
}
