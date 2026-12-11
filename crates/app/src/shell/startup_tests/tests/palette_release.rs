use super::*;
use hull_core::{Actor, AnswerOrigin, AwayIntervalId, PresenceMode, SetPresenceInput};
use hull_runtime::ShutdownMode;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises palette navigation and the subsequent correction through the real shell."
)]
async fn palette_selection_release_does_not_consume_a_later_correction_enter(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    let (root, runtime, executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    let mut answer = crate::runtime_data::test_support::ask_routed_question(&data);
    executor.block_on(async {
        let policy = runtime.away_policy().await.unwrap();
        runtime
            .set_presence(SetPresenceInput {
                actor: Actor::System,
                expected_revision: policy.revision,
                mode: PresenceMode::Away,
                interval: Some(AwayIntervalId::new()),
            })
            .await
            .unwrap();
        answer.answer.actor = Actor::System;
        answer.answer.origin = AnswerOrigin::Automatic {
            delegating_authority: Actor::User,
        };
        runtime.answer_decision(answer).await.unwrap();
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
    drop(data);
    drop(runtime);
    drop(executor);
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let (shell, window) = cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.simulate_keystrokes(if cfg!(windows) { "ctrl-k" } else { "cmd-k" });
    window.simulate_input("Inbox");
    let enter = gpui::Keystroke::parse("enter").unwrap();
    window.update(|window, cx| {
        window.dispatch_keystroke(enter.clone(), cx);
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent {
                keystroke: enter.clone(),
            }),
            cx,
        );
    });
    window
        .condition(&shell, |shell, _| {
            shell.destination == crate::shell::AppDestination::Inbox
        })
        .await;
    let tabs = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Answered")),
    )
    .await;
    window.simulate_click(
        tabs.iter()
            .find(|item| item.label() == Some("Answered"))
            .unwrap()
            .bounds()
            .center(),
        gpui::Modifiers::default(),
    );
    let actions = crate::notification_test_support::wait_for_rendered_view(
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
        actions
            .iter()
            .find(|item| item.label() == Some("Correct this answer"))
            .unwrap()
            .bounds()
            .center(),
        gpui::Modifiers::default(),
    );
    window.simulate_input("Prefer the reversible choice.");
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
    window.update(|window, cx| {
        window.dispatch_keystroke(enter.clone(), cx);
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke: enter }),
            cx,
        );
    });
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
}
