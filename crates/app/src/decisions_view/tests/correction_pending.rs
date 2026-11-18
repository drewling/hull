use super::*;
use hull_core::{Actor, AnswerOrigin, AwayIntervalId, CommandId, PresenceMode, SetPresenceInput};
use hull_runtime::{DecisionInboxFilter, ShutdownMode};

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "One gated write must remain unconfirmed across a real decision switch without a duplicate."
)]
async fn leaving_an_inflight_correction_preserves_the_draft_and_unconfirmed_outcome(
    cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::test_support;
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (root, store, runtime, executor, data) = test_support::decision_runtime_fixture();
    let mut first = test_support::create_routed_question(&data, &store);
    let mut second = test_support::create_routed_question(&data, &store);
    let decision = first.answer.decision;
    let other = second.answer.decision;
    executor.block_on(async {
        let policy = runtime.away_policy().await.unwrap();
        runtime
            .set_presence(SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::System,
                expected_revision: policy.revision,
                mode: PresenceMode::Away,
                interval: Some(AwayIntervalId::new()),
            })
            .await
            .unwrap();
        for answer in [&mut first, &mut second] {
            answer.answer.actor = Actor::System;
            answer.answer.origin = AnswerOrigin::Automatic {
                delegating_authority: Actor::User,
            };
            runtime.answer_decision(answer.clone()).await.unwrap();
        }
    });
    let (view, window) = cx.add_window_view(move |window, cx| {
        DecisionsView::new(&data, DecisionInboxFilter::Answered, window, cx)
    });
    window
        .condition(&view, |view, _| {
            has_row(view, decision) && has_row(view, other)
        })
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| select_row(view, decision, window, cx)));
    window
        .condition(&view, |view, _| {
            view.automatic_answer
                .as_ref()
                .is_some_and(|(id, _)| *id == decision)
        })
        .await;
    let start = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Correct this answer"))
        },
    )
    .await;
    window.simulate_click(
        start
            .iter()
            .find(|item| item.label() == Some("Correct this answer"))
            .unwrap()
            .bounds()
            .center(),
        gpui::Modifiers::default(),
    );
    window.simulate_input("Keep this draft while switching.");
    let record = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label() == Some("Record correction") && item.disabled() != Some(true)
            })
        },
    )
    .await;
    let gate = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    gate.execute_batch("BEGIN IMMEDIATE").unwrap();
    window.simulate_click(
        record
            .iter()
            .find(|item| item.label() == Some("Record correction"))
            .unwrap()
            .bounds()
            .center(),
        gpui::Modifiers::default(),
    );
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Recording correction…"))
        },
    )
    .await;
    window.update(|window, cx| view.update(cx, |view, cx| select_row(view, other, window, cx)));
    window.update(|window, cx| view.update(cx, |view, cx| select_row(view, decision, window, cx)));
    gate.execute_batch("COMMIT").unwrap();
    window
        .condition(&view, |view, _| {
            view.automatic_answer
                .as_ref()
                .is_some_and(|(id, _)| *id == decision)
        })
        .await;
    let start = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| item.label() == Some("Correct this answer"))
                && items.iter().any(|item| item.label() == Some("An earlier correction attempt may have saved. Check Settings > Learned before retrying."))
        },
    )
    .await;
    assert!(!start.iter().any(|item| item.label()
        == Some("Correction saved as Learned evidence. The profile may update later.")));
    window.simulate_click(
        start
            .iter()
            .find(|item| item.label() == Some("Correct this answer"))
            .unwrap()
            .bounds()
            .center(),
        gpui::Modifiers::default(),
    );
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx)
                .correction
                .as_ref()
                .unwrap()
                .editor
                .read(cx)
                .value(),
            "Keep this draft while switching."
        )
    });
    let profile = executor.block_on(runtime.user_profile()).unwrap();
    assert_eq!(
        profile.evidence.len(),
        1,
        "only the original user-initiated write is recorded"
    );
    assert!(
        profile.evidence[0]
            .text
            .contains("Keep this draft while switching.")
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
