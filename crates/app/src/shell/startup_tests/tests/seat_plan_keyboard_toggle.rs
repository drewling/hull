use super::*;
use hull_core::{
    AttemptId, ProjectId, RunId, RunState, SeatId, TaskId, TodoItem, TodoItemId, TodoPlanContent,
    TodoStatus,
};
use hull_runtime::{NewRun, ReplaceSeatTodoPlanInput, Store};
use std::sync::atomic::Ordering;
use std::time::Duration;

const PROJECT_NAME: &str =
    "Plan test for a long project name describing a rollout across multiple teams and milestones";
const POD_NAME: &str =
    "Builder pod for verifying long project seat breadcrumbs and persistent header actions";
const BUILDER_NAME: &str =
    "Builder responsible for the complete narrow window work plan and review journey";

fn seed_seat_plan(root: &std::path::Path, steps: &[TodoItemId]) -> (ProjectId, SeatId) {
    let store = Store::open(root.join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    store.create_project(project, PROJECT_NAME, root).unwrap();
    store
        .create_seat(project, seat, BUILDER_NAME, "worker")
        .unwrap();
    let pod = hull_core::PodId::new();
    store
        .create_pod(hull_core::CreatePodInput {
            project,
            pod,
            name: POD_NAME.into(),
            actor: hull_core::Actor::User,
        })
        .unwrap();
    store
        .set_seat_pod(hull_core::SetSeatPodInput {
            project,
            seat,
            pod: Some(pod),
            actor: hull_core::Actor::User,
        })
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
                items: steps
                    .iter()
                    .enumerate()
                    .map(|(index, id)| TodoItem {
                        id: *id,
                        title: format!("Saved step {}", index + 1),
                        status: if index == 0 {
                            TodoStatus::InProgress
                        } else {
                            TodoStatus::Pending
                        },
                        blocked_reason: None,
                    })
                    .collect(),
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

async fn check_pagination(
    window: &mut gpui::VisualTestContext,
    open_focus: &gpui::FocusHandle,
    steps: &[TodoItemId; 20],
) {
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Load more saved steps"))
        },
    )
    .await;
    let header = snapshots
        .iter()
        .find(|item| item.label() == Some("Close work plan"))
        .unwrap();
    let scroll_position = header.bounds().center() + gpui::point(gpui::px(-100.), gpui::px(74.));
    let scroll = |lines| gpui::ScrollWheelEvent {
        position: scroll_position,
        delta: gpui::ScrollDelta::Lines(gpui::point(0., lines)),
        ..Default::default()
    };
    let reachable = |item: &gpui_kit::base::test_support::ElementSnapshot| {
        item.label() == Some("Load more saved steps")
            && item.visible()
            && item.bounds().bottom() <= gpui::px(480.)
    };
    window.simulate_event(scroll(-60.));
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| items.iter().any(reachable),
    )
    .await;
    window.simulate_event(scroll(60.));
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        !window.update(|window, _| gpui_kit::base::test_support::snapshots(window)
            .iter()
            .any(reachable)),
        "scrolling back to the top must reset the wheel reveal before Tab"
    );
    assert!(
        window.update(|window, cx| window.focused(cx).as_ref() == Some(open_focus)),
        "wheel must leave the initial popover focus unchanged"
    );
    for tab in 1..=4 {
        dispatch_matched_platform_key(window, "tab");
        let (close_focused, focus_moved, continuation) = window.update(|window, cx| {
            let items = gpui_kit::base::test_support::snapshots(window);
            let close_focused = items
                .iter()
                .find(|item| item.label() == Some("Close work plan"))
                .and_then(|item| item.focused());
            let focus_moved = window.focused(cx).as_ref() != Some(open_focus);
            let continuation = items
                .iter()
                .find(|item| item.label() == Some("Load more saved steps"))
                .map(|item| (item.focused(), reachable(item), item.bounds()));
            (close_focused, focus_moved, continuation)
        });
        eprintln!(
            "Tab {tab}: Close focused={close_focused:?}; focus moved from dialog={focus_moved}; continuation={continuation:?}"
        );
        if tab == 1 {
            assert_eq!(
                close_focused,
                Some(true),
                "first Tab from the opened popover must focus Close work plan"
            );
        }
        if let Some((Some(true), _, _)) = continuation {
            window.run_until_parked();
            window.update(|window, _| {
                let footer = gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .find(|item| item.label() == Some("Load more saved steps"))
                    .expect("continuation remains mounted after focus");
                assert_eq!(footer.focused(), Some(true));
                assert!(
                    reachable(&footer),
                    "focused Load more is clipped after pending tasks settle: {:?}",
                    footer.bounds()
                );
            });
            break;
        }
        assert_ne!(tab, 4, "Tab never focused Load more");
    }
    dispatch_matched_platform_key(window, "enter");
    let step = |index: usize| {
        gpui::ElementId::from(gpui::SharedString::from(format!(
            "seat-plan-item-title-{}",
            steps[index]
        )))
    };
    let first_unloaded = step(8);
    assert!(
        !snapshots
            .iter()
            .any(|item| item.path().last() == Some(&first_unloaded)),
        "opening the plan must not automatically fetch its second page"
    );
    let (last_appended, next_page) = (step(15), step(16));
    let appended = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.path().last() == Some(&last_appended))
        },
    )
    .await;
    assert!(
        !appended
            .iter()
            .any(|item| item.path().last() == Some(&next_page)),
        "Return must append just one page"
    );
    let footer = appended
        .iter()
        .find(|item| reachable(item) && item.focused() == Some(true))
        .expect("Load more must remain visibly focused after the append");
    window.simulate_click(footer.bounds().center(), gpui::Modifiers::default());
    let last_step = step(19);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.path().last() == Some(&last_step))
                && !items
                    .iter()
                    .any(|item| item.label() == Some("Load more saved steps"))
        },
    )
    .await;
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
    let steps: [TodoItemId; 20] = std::array::from_fn(|_| TodoItemId::new());
    let (project, seat) = seed_seat_plan(root.path(), &steps);
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let (root_view, window) = cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let shell = window.update(|_, cx| {
        root_view
            .read(cx)
            .view()
            .clone()
            .downcast::<AppShell>()
            .unwrap()
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, _| window.activate_window());
    window.run_until_parked();
    assert!(window.update(|window, _| window.is_window_active()));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.switch_project(project, PROJECT_NAME.into(), true, cx);
            shell.request_project_home_load(cx);
        })
    });
    window
        .condition(&shell, |shell, _| {
            shell
                .snapshot
                .seats
                .iter()
                .find(|item| item.seat == seat)
                .is_some_and(|seat| {
                    shell.project_home.as_ref().is_some_and(|home| {
                        home.header_details_for_seat(seat).1.as_deref() == Some(POD_NAME)
                    })
                })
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
    let header = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Show work plan"))
        },
    )
    .await;
    for label in ["Show work plan", "Seat actions"] {
        let action = header
            .iter()
            .find(|item| item.label() == Some(label))
            .unwrap();
        assert!(
            action.visible() && action.bounds().right() <= gpui::px(760.),
            "{label} stays in bounds with the long breadcrumb"
        );
    }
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
    let trigger_focus = window.update(|window, cx| window.focused(cx).unwrap());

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
    let open_focus = window.update(|window, cx| window.focused(cx).unwrap());
    assert!(
        open_focus != trigger_focus,
        "opening must move focus off the trigger"
    );
    check_pagination(window, &open_focus, &steps).await;
    let close = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Close work plan") && item.visible())
            .expect("Close remains visible after the final page")
            .bounds()
            .center()
    });
    window.simulate_click(close, gpui::Modifiers::default());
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

    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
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
