use super::*;
use hull_core::user_profile::{UserCorrection, UserCorrectionOutcome};
use hull_core::{Actor, AnswerOrigin, AwayIntervalId, CommandId, PresenceMode, SetPresenceInput};
use hull_runtime::{DecisionInboxFilter, DecisionReadContext, ShutdownMode};

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The user action, exact retry, Forget and learning-off share one durable decision journey."
)]
async fn correcting_away_answer_records_user_evidence_without_replaying_it(
    cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::test_support;
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, store, runtime, executor, data) = test_support::decision_runtime_fixture();
    let project = data.project();
    let mut automatic = test_support::create_routed_question(&data, &store);
    let decision = automatic.answer.decision;
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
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
        automatic.answer.actor = Actor::System;
        automatic.answer.origin = AnswerOrigin::Automatic {
            delegating_authority: Actor::User,
        };
        runtime.answer_decision(automatic).await.unwrap();
    });
    let before = executor
        .block_on(runtime.get_decision(&context, Some(project), decision))
        .unwrap()
        .unwrap();
    let initial_revision = executor.block_on(runtime.user_profile()).unwrap().revision;
    let history = executor
        .block_on(runtime.decision_history_page(&context, Some(project), decision, None, 100))
        .unwrap();
    let wakes = executor
        .block_on(runtime.pending_wakes_due(project, hull_core::Timestamp::now(), 100))
        .unwrap();
    let (view, window) = cx.add_window_view(move |window, cx| {
        DecisionsView::new(&data, DecisionInboxFilter::Answered, window, cx)
    });
    window
        .condition(&view, |view, _| has_row(view, decision))
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| select_row(view, decision, window, cx)));
    window
        .condition(&view, |view, _| {
            view.automatic_answer
                .as_ref()
                .is_some_and(|(id, _)| *id == decision)
        })
        .await;
    let button = crate::notification_test_support::wait_for_rendered_view(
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
        button
            .iter()
            .find(|item| item.label() == Some("Correct this answer"))
            .unwrap()
            .bounds()
            .center(),
        gpui::Modifiers::default(),
    );
    window.simulate_keystrokes("j k");
    window.update(|_, cx| assert!(selected_is(view.read(cx), decision)));
    window.simulate_input("Prefer the reversible choice.");
    let button = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label() == Some("Record correction") && item.disabled() != Some(true)
            })
        },
    )
    .await;
    executor
        .block_on(runtime.set_profile_learning(initial_revision, false))
        .unwrap();
    let changed = executor.block_on(runtime.user_profile()).unwrap();
    executor
        .block_on(runtime.set_profile_learning(changed.revision, true))
        .unwrap();
    let revision = executor.block_on(runtime.user_profile()).unwrap().revision;
    window.simulate_click(
        button
            .iter()
            .find(|item| item.label() == Some("Record correction"))
            .unwrap()
            .bounds()
            .center(),
        gpui::Modifiers::default(),
    );
    crate::notification_test_support::wait_for_rendered_view(window, std::time::Duration::from_secs(5), |items| {
        items.iter().any(|item| item.label() == Some("Could not confirm whether the correction was saved. Check Learned before trying again."))
    }).await;
    assert!(
        executor
            .block_on(runtime.user_profile())
            .unwrap()
            .evidence
            .is_empty()
    );
    let close = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Close")),
    )
    .await;
    window.simulate_click(
        close
            .iter()
            .find(|item| item.label() == Some("Close"))
            .unwrap()
            .bounds()
            .center(),
        gpui::Modifiers::default(),
    );
    let restart = crate::notification_test_support::wait_for_rendered_view(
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
        restart
            .iter()
            .find(|item| item.label() == Some("Correct this answer"))
            .unwrap()
            .bounds()
            .center(),
        gpui::Modifiers::default(),
    );
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label() == Some("Record correction") && item.disabled() != Some(true)
            })
        },
    )
    .await;
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        assert!(
            !view
                .read(cx)
                .correction
                .as_ref()
                .unwrap()
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label() == Some("Record correction") && item.focused() == Some(true)
            })
        },
    )
    .await;
    let enter = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label()
                    == Some("Correction saved as Learned evidence. The profile may update later.")
            })
        },
    )
    .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Record correction")
                    && item.focused() == Some(true))
        );
    });
    let saved = executor.block_on(runtime.user_profile()).unwrap();
    assert_eq!(saved.evidence.len(), 1);
    assert_eq!(
        saved.evidence[0].source,
        hull_core::ProfileEvidenceSource::Override(decision)
    );
    let evidence: serde_json::Value = serde_json::from_str(&saved.evidence[0].text).unwrap();
    assert_eq!(
        evidence["user_correction"],
        "jkPrefer the reversible choice."
    );
    let retry = UserCorrection {
        decision,
        profile_revision: revision,
        text: "jkPrefer the reversible choice.".into(),
    };
    assert!(
        executor
            .block_on(runtime.record_user_correction(&context, Some(project), retry.clone()))
            .is_err()
    );
    executor
        .block_on(runtime.forget_profile_evidence(saved.revision, saved.evidence[0].id))
        .unwrap();
    assert!(
        executor
            .block_on(runtime.record_user_correction(&context, Some(project), retry))
            .is_err()
    );
    let forgotten = executor.block_on(runtime.user_profile()).unwrap();
    assert!(forgotten.evidence.is_empty());
    assert_eq!(
        executor
            .block_on(runtime.get_decision(&context, Some(project), decision))
            .unwrap()
            .unwrap(),
        before
    );
    assert_eq!(
        executor
            .block_on(runtime.decision_history_page(&context, Some(project), decision, None, 100))
            .unwrap(),
        history
    );
    assert_eq!(
        executor
            .block_on(runtime.pending_wakes_due(project, hull_core::Timestamp::now(), 100))
            .unwrap(),
        wakes
    );
    executor
        .block_on(runtime.set_profile_learning(forgotten.revision, false))
        .unwrap();
    let paused = executor.block_on(runtime.user_profile()).unwrap();
    let outcome = executor
        .block_on(runtime.record_user_correction(
            &context,
            Some(project),
            UserCorrection {
                decision,
                profile_revision: paused.revision,
                text: "Another explicit correction".into(),
            },
        ))
        .unwrap();
    assert_eq!(outcome, UserCorrectionOutcome::LearningPaused);
    assert_eq!(executor.block_on(runtime.user_profile()).unwrap(), paused);
    let mut close_focused = false;
    for _ in 0..8 {
        window.simulate_keystrokes("tab");
        close_focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Close") && item.focused() == Some(true))
        });
        if close_focused {
            break;
        }
    }
    assert!(
        close_focused,
        "Close remains keyboard reachable after recording"
    );
    let enter = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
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
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label() == Some("Learning is off. Enable it in Settings > Learned, then close and reopen this correction.")
            })
        },
    )
    .await;
    assert_eq!(executor.block_on(runtime.user_profile()).unwrap(), paused);
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
