use super::*;
use hull_core::{ProjectId, RunId, SeatId, TodoItem, TodoItemId, TodoStatus};
use std::sync::atomic::Ordering;
use std::time::Duration;

const PROJECT_NAME: &str =
    "Plan test for a long project name describing a rollout across multiple teams and milestones";
const POD_NAME: &str =
    "Builder pod for verifying long project seat breadcrumbs and persistent header actions";
const BUILDER_NAME: &str =
    "Builder responsible for the complete narrow window work plan and review journey";

fn seed_seat_plan(root: &std::path::Path, steps: &[TodoItemId]) -> (ProjectId, SeatId) {
    use crate::runtime_data::test_support::{generate_saved_plan, scripted_host_runtime};
    use hull_runtime::testing::{ScriptedProvider, text_turn, tool_calls_turn};

    let project_root = root.join("project");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let lead = SeatId::new();
    let mut seats = vec![
        serde_json::json!({"id": seat, "name": BUILDER_NAME, "role": "worker", "instructions": "instructions.md"}),
        serde_json::json!({"id": lead, "name": "Lead", "role": "worker", "instructions": "instructions.md"}),
    ];
    seats.extend(["Reviewer", "Designer", "Researcher"].map(|name| {
        serde_json::json!({"id": SeatId::new(), "name": name, "role": "worker", "instructions": "instructions.md"})
    }));
    let definition = serde_json::json!({
        "version": 1,
        "project": {"id": project, "name": PROJECT_NAME},
        "project_lead_seat_id": lead,
        "seats": seats,
        "pods": [{"id": hull_core::PodId::new(), "name": POD_NAME, "members": [seat]}],
    });
    std::fs::create_dir_all(project_root.join(".hull")).unwrap();
    std::fs::write(project_root.join("instructions.md"), "Review this task.").unwrap();
    std::fs::write(
        project_root.join(".hull/project.json"),
        definition.to_string(),
    )
    .unwrap();
    let items: Vec<_> = steps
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
        .collect();
    let provider = ScriptedProvider::new(vec![
        tool_calls_turn(&[(
            "save-plan",
            "todo",
            serde_json::json!({"action": "replace", "expected_revision": 0, "items": items}),
        )]),
        text_turn("I will inspect the workspace."),
    ]);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let runtime = scripted_host_runtime(root, std::sync::Arc::new(provider)).await;
        runtime
            .import_project_folder(project_root)
            .await
            .unwrap()
            .unwrap();
        generate_saved_plan(&runtime, project, seat, RunId::new()).await;
        runtime
            .shutdown(hull_runtime::ShutdownMode::Drain)
            .await
            .unwrap();
    });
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
    let trigger = header
        .iter()
        .find(|item| item.label() == Some("Show work plan"))
        .unwrap()
        .bounds()
        .center();
    window.simulate_click(trigger, gpui::Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Close work plan"))
        },
    )
    .await;
    let plan_focus = window.update(|window, cx| window.focused(cx).unwrap());
    for width in [240., 760.] {
        window.simulate_resize(gpui::size(gpui::px(width), gpui::px(480.)));
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            assert_eq!(
                window.focused(cx).as_ref(),
                Some(&plan_focus),
                "deferred seat autofocus must not take focus from the open Work Plan"
            );
        });
    }
    for _ in 0..3 {
        dispatch_matched_platform_key(window, "tab");
    }
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let more = items
            .iter()
            .find(|item| item.label() == Some("Load more saved steps"))
            .expect("continuation remains mounted");
        assert_eq!(
            more.focused(),
            Some(true),
            "click-opened plan must Tab to continuation"
        );
        assert!(
            more.visible() && more.bounds().bottom() <= gpui::px(480.),
            "focused continuation must be visible: {:?}",
            more.bounds()
        );
        let first_unloaded = gpui::ElementId::from(gpui::SharedString::from(format!(
            "seat-plan-item-title-{}",
            steps[8]
        )));
        assert!(
            !items
                .iter()
                .any(|item| item.path().last() == Some(&first_unloaded)),
            "Tab must not load another page"
        );
    });
    let close = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Close work plan"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(close, gpui::Modifiers::default());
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

    let trigger = final_snapshots
        .iter()
        .find(|item| item.label() == Some("Show work plan"))
        .unwrap()
        .bounds()
        .center();
    window.simulate_click(trigger, gpui::Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Close work plan"))
        },
    )
    .await;
    let panel = window.debug_bounds("seat-work-plan-panel").unwrap();
    assert_eq!(panel.size.width, gpui::px(272.));
    window.simulate_resize(gpui::size(gpui::px(240.), gpui::px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let panel = window.debug_bounds("seat-work-plan-panel").unwrap();
    assert!(
        panel.left() >= gpui::px(0.) && panel.right() <= gpui::px(240.),
        "Work Plan must fit the narrow viewport: {panel:?}"
    );
}
