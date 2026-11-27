use super::*;
use hull_core::{
    AttemptId, ProjectId, RunId, RunState, SeatId, TaskId, TodoItem, TodoItemId, TodoPlanContent,
    TodoStatus,
};
use hull_runtime::{NewRun, ReplaceSeatTodoPlanInput, Store};
use std::sync::atomic::Ordering;
use std::time::Duration;

fn seed_seat_plan(root: &std::path::Path) -> (ProjectId, SeatId) {
    let store = Store::open(root.join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    store.create_project(project, "Plan test", root).unwrap();
    store
        .create_seat(project, seat, "Builder", "worker")
        .unwrap();
    for name in ["Reviewer", "Designer", "Researcher", "Lead"] {
        store
            .create_seat(project, SeatId::new(), name, "worker")
            .unwrap();
    }
    store.create_task(project, task, "Test task", seat).unwrap();
    store
        .begin_run(&NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "fixture".into(),
            model: "fixture".into(),
        })
        .unwrap();
    store
        .replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
            seat,
            run,
            attempt: AttemptId::FIRST,
            owner: seat,
            expected_revision: 0,
            content: TodoPlanContent {
                items: vec![TodoItem {
                    id: TodoItemId::new(),
                    title: "Pending step".into(),
                    status: TodoStatus::InProgress,
                    blocked_reason: None,
                }],
            },
        })
        .unwrap();
    for (role, text) in [
        (hull_core::Role::User, "Review this task"),
        (hull_core::Role::Assistant, "I will inspect the workspace."),
        (hull_core::Role::User, "Then report back."),
    ] {
        let message = hull_core::Message::new(
            hull_core::MessageId::new(),
            role,
            vec![hull_core::ContentBlock::Text { text: text.into() }],
        );
        store
            .append_transcript(run, AttemptId::FIRST, &message)
            .unwrap();
    }
    store
        .finish_run(run, RunState::Completed, seat, None)
        .unwrap();
    (project, seat)
}

fn dispatch_matched_platform_key(window: &mut gpui::VisualTestContext, name: &str) {
    let keystroke = gpui::Keystroke::parse(name).unwrap();
    window.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
            cx,
        );
        window.draw(cx).clear(cx);
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The real shell, seat plan, and matched key pairs form one keyboard journey."
)]
async fn seat_work_plan_popover_opens_with_enter_and_space_without_sending_the_draft(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let (project, seat) = seed_seat_plan(root.path());
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let (shell, window) = cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(800.)));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.switch_project(project, "Plan test".into(), true, cx)
        })
    });
    window
        .condition(&shell, |shell, _| {
            shell.snapshot.seats.iter().any(|item| item.seat == seat)
        })
        .await;
    window.simulate_keystrokes("cmd-k");
    window.simulate_input("Builder");
    let palette_enter = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: palette_enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: palette_enter,
    });
    window
        .condition(&shell, |shell, cx| {
            shell
                .active_seat_view(cx)
                .is_some_and(|view| view.read(cx).target().seat == seat)
        })
        .await;
    let chat = window.update(|_, cx| shell.read(cx).seat_view.clone().unwrap());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Show work plan"))
        },
    )
    .await;
    let (_subscription, sends) =
        window.update(|_, cx| crate::seat_view::tests::observe_composer_send(&chat, cx));
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Keep this draft");

    let mut focused = false;
    for _ in 0..30 {
        window.simulate_keystrokes("shift-tab");
        focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Show work plan") && item.focused() == Some(true))
        });
        if focused {
            break;
        }
    }
    assert!(focused, "the work plan should be keyboard reachable");

    dispatch_matched_platform_key(window, "enter");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Hide work plan"))
        },
    )
    .await;
    assert_eq!(
        sends.load(Ordering::SeqCst),
        0,
        "Enter must not send the draft"
    );
    dispatch_matched_platform_key(window, "escape");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Show work plan"))
        },
    )
    .await;

    focused = false;
    for _ in 0..30 {
        window.simulate_keystrokes("shift-tab");
        focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Show work plan") && item.focused() == Some(true))
        });
        if focused {
            break;
        }
    }
    assert!(
        focused,
        "the work plan should remain keyboard reachable after dismissal"
    );

    dispatch_matched_platform_key(window, "space");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Hide work plan"))
        },
    )
    .await;
    assert_eq!(
        sends.load(Ordering::SeqCst),
        0,
        "Space must not send the draft"
    );
    dispatch_matched_platform_key(window, "escape");
    let final_snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Show work plan"))
        },
    )
    .await;
    assert_eq!(sends.load(Ordering::SeqCst), 0);
    assert!(
        final_snapshots
            .iter()
            .any(|item| item.value() == Some("Keep this draft")),
        "the composer draft should remain after matched Enter and Space"
    );
}
