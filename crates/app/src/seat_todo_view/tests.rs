use super::*;
use crate::runtime_data::test_support::generate_saved_plan;
use hull_core::RunId;
use hull_runtime::ShutdownMode;

#[gpui::test]
fn focused_plan_continuation_keeps_room_for_its_outline(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let seat = hull_core::SeatId::new();
    let target = SeatViewTarget {
        project: None,
        seat,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatTodoView::new(data.host_data(), target, SeatAttention::None, window, cx)
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task.take();
            view.state = TodoPlanLoadState::Ready(TodoPlanPages {
                items: (0..8)
                    .map(|i| hull_core::TodoItem {
                        id: hull_core::TodoItemId::new(),
                        title: format!("Plan step {i}"),
                        status: TodoStatus::Pending,
                        blocked_reason: None,
                    })
                    .collect(),
                total_items: 16,
                next_cursor: Some(hull_core::TodoPlanCursor {
                    project: None,
                    seat,
                    revision: 1,
                    offset: 8,
                }),
                loading_more: false,
                continuation_error: None,
            });
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.blur(cx);
    });
    let mut found = false;
    for _ in 0..10 {
        window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            if let Some(item) = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| {
                    item.label() == Some("Load more saved steps") && item.focused() == Some(true)
                })
            {
                let viewport = view.read(cx).plan_scroll.bounds();
                assert!(
                    item.bounds().bottom() + gpui::px(crate::theme::spacing::XXS)
                        <= viewport.bottom(),
                    "focused continuation has no outline clearance: {:?} in {:?}",
                    item.bounds(),
                    viewport
                );
                found = true;
            }
        });
        if found {
            break;
        }
    }
    assert!(found, "continuation is focusable");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            if let TodoPlanLoadState::Ready(plan) = &mut view.state {
                plan.continuation_error = Some(Rc::new(()));
            }
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let retry = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Retry loading more saved steps"))
            .unwrap();
        assert_eq!(
            retry.focused(),
            Some(true),
            "Retry retains continuation focus"
        );
        let viewport = view.read(cx).plan_scroll.bounds();
        assert!(
            retry.bounds().top() >= viewport.top() && retry.bounds().bottom() <= viewport.bottom()
        );
        view.update(cx, |view, cx| view.load_more(window, cx));
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label() == Some("Loading more saved steps…")
                        && item.focused() == Some(true)
                })
        );
    });
}

#[gpui::test]
fn stale_plan_continuation_cannot_load_a_new_target_cursor_or_failure(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let seat = hull_core::SeatId::new();
    let target = SeatViewTarget {
        project: None,
        seat,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatTodoView::new(data.host_data(), target, SeatAttention::None, window, cx)
    });
    let retry = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task.take();
            view.expanded = true;
            view.state = TodoPlanLoadState::Ready(TodoPlanPages {
                items: vec![hull_core::TodoItem {
                    id: hull_core::TodoItemId::new(),
                    title: "Saved step".into(),
                    status: TodoStatus::Pending,
                    blocked_reason: None,
                }],
                total_items: 3,
                next_cursor: Some(hull_core::TodoPlanCursor {
                    project: None,
                    seat,
                    revision: 1,
                    offset: 1,
                }),
                loading_more: false,
                continuation_error: None,
            });
            cx.notify();
        });
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Load more saved steps"))
            .expect("continuation is available")
            .bounds()
    });
    window.update(|window, cx| {
        let down = gpui::MouseDownEvent {
            position: retry.center(),
            button: gpui::MouseButton::Left,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        };
        let up = gpui::MouseUpEvent {
            position: retry.center(),
            button: gpui::MouseButton::Left,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
        };
        window.dispatch_event(gpui::InputEvent::to_platform_input(down.clone()), cx);
        view.update(cx, |view, _| view.target.seat = hull_core::SeatId::new());
        window.dispatch_event(gpui::InputEvent::to_platform_input(up.clone()), cx);
        assert!(view.read(cx).load_task.is_none());
        assert!(
            matches!(&view.read(cx).state, TodoPlanLoadState::Ready(plan) if !plan.loading_more)
        );

        view.update(cx, |view, _| view.target = target);
        window.draw(cx).clear(cx);
        window.dispatch_event(gpui::InputEvent::to_platform_input(down), cx);
        view.update(cx, |view, _| {
            if let TodoPlanLoadState::Ready(plan) = &mut view.state {
                plan.next_cursor.as_mut().unwrap().offset = 2;
            }
        });
        window.dispatch_event(gpui::InputEvent::to_platform_input(up), cx);
        assert!(view.read(cx).load_task.is_none());
        assert!(
            matches!(&view.read(cx).state, TodoPlanLoadState::Ready(plan) if !plan.loading_more)
        );

        view.update(cx, |view, cx| {
            if let TodoPlanLoadState::Ready(plan) = &mut view.state {
                plan.continuation_error = Some(Rc::new(()));
            }
            cx.notify();
        });
        window.draw(cx).clear(cx);
        let retry = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Retry loading more saved steps"))
            .unwrap()
            .bounds()
            .center();
        window.dispatch_event(
            gpui::InputEvent::to_platform_input(gpui::MouseDownEvent {
                position: retry,
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        view.update(cx, |view, _| {
            if let TodoPlanLoadState::Ready(plan) = &mut view.state {
                plan.continuation_error = Some(Rc::new(()));
            }
        });
        window.dispatch_event(
            gpui::InputEvent::to_platform_input(gpui::MouseUpEvent {
                position: retry,
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            }),
            cx,
        );
        assert!(view.read(cx).load_task.is_none());
    });
}

#[test]
fn waiting_plan_copy_uses_one_plain_reason() {
    let item = hull_core::TodoItem {
        id: hull_core::TodoItemId::new(),
        title: "Check project dependencies".into(),
        status: TodoStatus::InProgress,
        blocked_reason: Some("Waiting for package scan".into()),
    };
    assert_eq!(
        plan_item_copy(&item, false),
        (
            "Check project dependencies",
            Some("Waiting for package scan")
        )
    );

    let stale_item = hull_core::TodoItem {
        id: hull_core::TodoItemId::new(),
        title: "Blocked: Resume work after seat recovery".into(),
        status: TodoStatus::InProgress,
        blocked_reason: Some("The seat has not checked in".into()),
    };
    assert_eq!(
        plan_item_copy(&stale_item, true),
        ("Resume work after seat recovery", Some(SEAT_RECOVERY_WAIT))
    );
}

#[gpui::test]
async fn large_saved_plan_shows_its_first_page_without_changing_it(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let seat = runtime.hull_seat_id();
    let items = (0..4_000)
        .map(|index| hull_core::TodoItem {
            id: hull_core::TodoItemId::new(),
            title: "x".repeat(256),
            status: if index == 0 {
                TodoStatus::InProgress
            } else {
                TodoStatus::Completed
            },
            blocked_reason: None,
        })
        .collect::<Vec<_>>();
    let json = serde_json::to_string(&items).unwrap();
    assert!(json.len() > 1_000_000);
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection
        .execute(
            "UPDATE seats SET todo_revision=1,todo_items_json=?2 WHERE id=?1",
            rusqlite::params![seat.to_string(), json],
        )
        .unwrap();
    let target = SeatViewTarget {
        project: None,
        seat,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatTodoView::new(data.host_data(), target, SeatAttention::None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan) if plan.items.len() == hull_core::TODO_PLAN_PAGE_SIZE && plan.next_cursor.is_some())
        })
        .await;
    let unchanged: String = connection
        .query_row(
            "SELECT todo_items_json FROM seats WHERE id=?1",
            [seat.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unchanged, json);
}

#[gpui::test]
async fn missing_seat_plan_does_not_claim_the_saved_plan_is_too_large(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let target = SeatViewTarget {
        project: None,
        seat: hull_core::SeatId::new(),
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatTodoView::new(data.host_data(), target, SeatAttention::None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            matches!(view.state, TodoPlanLoadState::Failed(_))
        })
        .await;
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry loading the work plan"))
            .expect("retry is available")
            .bounds()
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window.update(|_, cx| assert!(matches!(view.read(cx).state, TodoPlanLoadState::Loading)));
    window
        .condition(&view, |view, _| {
            matches!(view.state, TodoPlanLoadState::Failed(_))
        })
        .await;
}

#[gpui::test]
async fn stale_work_plan_retry_does_not_reload_a_changed_target_or_failure(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let target = SeatViewTarget {
        project: None,
        seat: hull_core::SeatId::new(),
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatTodoView::new(data.host_data(), target, SeatAttention::None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            matches!(view.state, TodoPlanLoadState::Failed(_))
        })
        .await;
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry loading the work plan"))
            .expect("retry is available")
            .bounds()
    });
    let other = SeatViewTarget {
        project: target.project,
        seat: hull_core::SeatId::new(),
    };
    window.update(|window, cx| {
        window.dispatch_event(
            gpui::InputEvent::to_platform_input(gpui::MouseDownEvent {
                position: retry.center(),
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        view.update(cx, |view, _| view.target = other);
        window.dispatch_event(
            gpui::InputEvent::to_platform_input(gpui::MouseUpEvent {
                position: retry.center(),
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            }),
            cx,
        );
        assert_eq!(view.read(cx).target, other);
        assert!(matches!(view.read(cx).state, TodoPlanLoadState::Failed(_)));

        view.update(cx, |view, _| view.target = target);
        window.draw(cx).clear(cx);
        window.dispatch_event(
            gpui::InputEvent::to_platform_input(gpui::MouseDownEvent {
                position: retry.center(),
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        let replacement = Rc::new(());
        view.update(cx, |view, _| view.state = TodoPlanLoadState::Failed(replacement.clone()));
        window.dispatch_event(
            gpui::InputEvent::to_platform_input(gpui::MouseUpEvent {
                position: retry.center(),
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            }),
            cx,
        );
        assert!(matches!(&view.read(cx).state, TodoPlanLoadState::Failed(live) if Rc::ptr_eq(live, &replacement)));
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "One mounted plan checks repeated saves, refresh, and long-title rendering."
)]
async fn hull_plan_reads_and_refreshes_saved_steps(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    use hull_core::{ContentBlock, Message, MessageId, Role};
    use hull_runtime::{
        DeliverSeatMessageInput, RouteId, SeatMessageExecution, testing::ScriptedProvider,
    };
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let long_title = "Implement the approved work plan and validate the result across light and dark appearances";
    let turns = ["Hull saved step", "Updated Hull step", long_title]
        .into_iter()
        .zip(0..)
        .flat_map(|(title, revision)| plan_turns(revision, [title.to_owned()]))
        .collect();
    let runtime = executor.block_on(crate::runtime_data::test_support::scripted_host_runtime(
        root.path(),
        std::sync::Arc::new(ScriptedProvider::new(turns)),
    ));
    let seat = runtime.hull_seat_id();
    let save_step = || {
        executor.block_on(async {
            let delivery = runtime
                .send_to_seat_with_cancellation(
                    DeliverSeatMessageInput {
                        seat,
                        message: Message::new(
                            MessageId::new(),
                            Role::User,
                            vec![ContentBlock::Text {
                                text: "Save the Hull plan".into(),
                            }],
                        ),
                        execution: SeatMessageExecution {
                            run: RunId::new(),
                            work: None,
                            route: RouteId::from("host-wake-test"),
                            max_output_tokens: None,
                        },
                    },
                    tokio_util::sync::CancellationToken::new(),
                )
                .await
                .unwrap();
            delivery.wait_for_completion().await.unwrap();
        })
    };
    save_step();
    let host = crate::runtime_data::test_support::host_without_projects(
        runtime.clone(),
        executor.handle().clone(),
    );
    let target = SeatViewTarget {
        project: None,
        seat,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatTodoView::new(host, target, SeatAttention::None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
        if plan.items.first().is_some_and(|item| item.title == "Hull saved step"))
        })
        .await;
    save_step();
    window.update(|window, cx| view.update(cx, |view, cx| view.refresh(window, cx)));
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
                if plan.items.first().is_some_and(|item| item.title == "Updated Hull step"))
        })
        .await;
    save_step();
    window.update(|window, cx| view.update(cx, |view, cx| view.refresh(window, cx)));
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
                if plan.items.first().is_some_and(|item| item.title == long_title))
        })
        .await;
    let id = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let TodoPlanLoadState::Ready(plan) = &view.read(cx).state else {
            panic!("saved plan should be ready");
        };
        plan.items.first().unwrap().id
    });
    let title_id = gpui::ElementId::from(format!("seat-plan-item-title-{id}"));
    let status_id = gpui::ElementId::from(format!("seat-plan-item-status-{id}"));
    let (title, status) = window.update(|window, _| {
        let items = gpui_kit::base::test_support::snapshots(window);
        let title = items
            .iter()
            .find(|item| item.path().last() == Some(&title_id))
            .expect("long title is rendered")
            .bounds();
        let status = items
            .iter()
            .find(|item| item.path().last() == Some(&status_id))
            .expect("status is rendered")
            .bounds();
        (title, status)
    });
    assert!(title.size.height > px(WORK_PLAN_TEXT_LINE_HEIGHT + WORK_PLAN_TITLE_BOTTOM));
    assert!(
        status.top() >= title.bottom(),
        "status must not overlap the wrapped title"
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The real plans and blocked target switches form one cancellation journey."
)]
async fn rapid_seat_switch_loads_the_final_seat_plan(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = hull_runtime::testing::ScriptedProvider::new(
        plan_turns(0, ["First saved plan".into()])
            .into_iter()
            .chain(plan_turns(0, ["Second saved plan".into()]))
            .collect(),
    );
    let runtime = executor.block_on(crate::runtime_data::test_support::scripted_host_runtime(
        root.path(),
        std::sync::Arc::new(provider),
    ));
    let project = hull_core::ProjectId::new();
    let first = hull_core::SeatId::new();
    let second = hull_core::SeatId::new();
    executor.block_on(async {
        runtime
            .create_project(project, "Test project".into(), root.path().to_owned())
            .await
            .unwrap();
        for (seat, name) in [(first, "First"), (second, "Second")] {
            runtime
                .create_seat(project, seat, name.into(), "worker".into())
                .await
                .unwrap();
            generate_saved_plan(&runtime, project, seat, RunId::new()).await;
        }
    });
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Test project",
    );
    let snapshot = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap();
    let first_seat = snapshot
        .seats
        .iter()
        .find(|item| item.seat == first)
        .unwrap()
        .clone();
    let second_seat = snapshot
        .seats
        .iter()
        .find(|item| item.seat == second)
        .unwrap()
        .clone();
    let target = SeatViewTarget {
        project: Some(project),
        seat: first,
    };
    let initial = data.clone();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        SeatTodoView::new(initial.host_data(), target, SeatAttention::None, window, cx)
    });
    window.condition(&view, |view, _| matches!(&view.state, TodoPlanLoadState::Ready(plan) if plan.items.first().is_some_and(|item| item.title == "First saved plan"))).await;
    let blocked_reads = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(&data, &second_seat, window, cx)
        })
    });
    window.run_until_parked();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(&data, &first_seat, window, cx)
        })
    });
    drop(blocked_reads);
    window.condition(&view, |view, _| matches!(&view.state, TodoPlanLoadState::Ready(plan) if plan.items.first().is_some_and(|item| item.title == "First saved plan"))).await;
    window.update(|_, cx| assert_eq!(view.read(cx).target.seat, first));
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises persisted loading and projection refresh in one mounted view."
)]
async fn saved_seat_plan_refresh_shows_new_plan_data(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = hull_runtime::testing::ScriptedProvider::new(
        plan_turns(0, (0..40).map(|index| format!("Saved step {index}")))
            .into_iter()
            .chain(plan_turns(1, ["Refreshed saved step".into()]))
            .collect(),
    );
    let runtime = executor.block_on(crate::runtime_data::test_support::scripted_host_runtime(
        root.path(),
        std::sync::Arc::new(provider),
    ));
    let project = hull_core::ProjectId::new();
    let target = SeatViewTarget {
        project: Some(project),
        seat: hull_core::SeatId::new(),
    };
    executor.block_on(async {
        runtime
            .create_project(project, "Todo plan".into(), root.path().to_owned())
            .await
            .unwrap();
        runtime
            .create_seat(project, target.seat, "Builder".into(), "implementer".into())
            .await
            .unwrap();
        generate_saved_plan(&runtime, project, target.seat, RunId::new()).await;
    });
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Todo plan",
    );
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatTodoView::new(data.host_data(), target, SeatAttention::None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            matches!(view.state, TodoPlanLoadState::Ready(_))
        })
        .await;
    window.update(|_, cx| {
        assert!(matches!(
            &view.read(cx).state,
            TodoPlanLoadState::Ready(plan)
                if plan.items.first().is_some_and(|item| item.title == "Saved step 0")
        ));
    });

    executor.block_on(generate_saved_plan(
        &runtime,
        project,
        target.seat,
        RunId::new(),
    ));
    window.update(|window, cx| {
        assert!(
            matches!(&view.read(cx).state, TodoPlanLoadState::Ready(plan)
            if plan.items[0].title == "Saved step 0")
        );
        view.update(cx, |view, cx| view.refresh(window, cx));
    });
    window.condition(&view, |view, _| matches!(&view.state, TodoPlanLoadState::Ready(plan) if plan.items[0].title == "Refreshed saved step")).await;
    window.update(|_, cx| {
        assert!(
            matches!(&view.read(cx).state, TodoPlanLoadState::Ready(plan)
            if plan.items[0].title == "Refreshed saved step")
        );
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

fn plan_turns(
    revision: u64,
    titles: impl IntoIterator<Item = String>,
) -> [hull_runtime::testing::Turn; 2] {
    use hull_runtime::testing::{text_turn, tool_calls_turn};
    let items: Vec<_> = titles
        .into_iter()
        .enumerate()
        .map(|(index, title)| hull_core::TodoItem {
            id: hull_core::TodoItemId::new(),
            title,
            status: if index == 0 {
                TodoStatus::InProgress
            } else {
                TodoStatus::Pending
            },
            blocked_reason: None,
        })
        .collect();
    [
        tool_calls_turn(&[(
            &format!("save-plan-{revision}"),
            "todo",
            serde_json::json!({"action": "replace", "expected_revision": revision, "items": items}),
        )]),
        text_turn("Plan saved"),
    ]
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Runs two real plan revisions around the mounted cursor read."
)]
async fn stale_todo_plan_cursor_clears_old_steps_until_refresh(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    use hull_runtime::testing::ScriptedProvider;
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = std::sync::Arc::new(ScriptedProvider::new(
        plan_turns(0, (0..10).map(|i| format!("Old step {i}")))
            .into_iter()
            .chain(plan_turns(1, (0..10).map(|i| format!("New step {i}"))))
            .collect(),
    ));
    let runtime = executor.block_on(crate::runtime_data::test_support::scripted_host_runtime(
        root.path(),
        provider,
    ));
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    let target = SeatViewTarget {
        project: Some(project),
        seat,
    };
    executor.block_on(async {
        runtime
            .create_project(project, "Test project".into(), root.path().to_owned())
            .await
            .unwrap();
        runtime
            .create_seat(project, seat, "Builder".into(), "worker".into())
            .await
            .unwrap();
    });
    let save_plan =
        || executor.block_on(generate_saved_plan(&runtime, project, seat, RunId::new()));
    save_plan();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Test project",
    );
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        SeatTodoView::new(data.host_data(), target, SeatAttention::None, window, cx)
    });
    window.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
                if plan.items.len() == hull_core::TODO_PLAN_PAGE_SIZE)
        })
        .await;
    save_plan();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| {
            view.continuation_focus.focus(window, cx);
            window.focus_next(cx);
            assert!(view.continuation_focus.contains_focused(window, cx));
            view.load_more(window, cx);
        });
    });
    window
        .condition(&view, |view, _| {
            matches!(view.state, TodoPlanLoadState::Failed(_))
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label() == Some("Close work plan") && item.focused() == Some(true)
                })
        );
        view.update(cx, |view, cx| view.refresh(window, cx));
    });
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
                if plan.items.first().is_some_and(|item| item.title == "New step 0"))
        })
        .await;
}

#[gpui::test]
fn dismissed_work_plan_toast_reveals_retry_and_does_not_reannounce(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::toast_stack::ToastWindowExt as _;
    use std::{cell::RefCell, rc::Rc};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let target = SeatViewTarget {
        project: None,
        seat: hull_core::SeatId::new(),
    };
    let saved = Rc::new(RefCell::new(None));
    let saved_view = saved.clone();
    let (_, window) = test_cx.add_window_view(|window, cx| {
        let view = cx
            .new(|cx| SeatTodoView::new(data.host_data(), target, SeatAttention::None, window, cx));
        *saved_view.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = saved.borrow().as_ref().unwrap().clone();
    window.simulate_resize(gpui::size(px(760.), px(480.)));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task.take();
            view.state = TodoPlanLoadState::Failed(Rc::new(()));
            view.set_popup_open(true, window, cx);
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let focus = view.read(cx).toast_scope.focus().clone();
        focus.focus(window, cx);
        assert_eq!(window.toasts(cx).len(), 1);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Retry loading the work plan"))
        );
    });
    let (dismiss, stale_retry) = window.update(|window, _| {
        let items = gpui_kit::base::test_support::snapshots(window);
        let position = |label| {
            items
                .iter()
                .find(|item| item.label() == Some(label))
                .unwrap()
                .bounds()
                .center()
        };
        (position("Dismiss"), position("Retry"))
    });
    window.update(|window, cx| {
        window.focus_next(cx);
        window.focus_next(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Dismiss") && item.focused() == Some(true))
        );
    });
    window.simulate_click(dismiss, gpui::Modifiers::default());
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            matches!(view.read(cx).state, TodoPlanLoadState::Failed(_)),
            "dismissed toast Retry must not reload"
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Retry loading the work plan")
                    && item.focused() == Some(true))
        );
        assert!(!view.read(cx).feedback_visible);
    });
    window.simulate_click(stale_retry, gpui::Modifiers::default());
    window.update(|window, cx| {
        assert!(
            matches!(view.read(cx).state, TodoPlanLoadState::Failed(_)),
            "dismissed toast Retry must not reload"
        );
        view.update(cx, |view, cx| {
            view.set_popup_open(false, window, cx);
            view.set_popup_open(true, window, cx);
        });
        assert!(
            !view.read(cx).feedback_visible,
            "reopening does not reannounce a dismissed failure"
        );
    });
    window.simulate_click(stale_retry, gpui::Modifiers::default());
    window.update(|window, cx| {
        assert!(
            matches!(view.read(cx).state, TodoPlanLoadState::Failed(_)),
            "old toast Retry must not reload after reopen"
        );
        view.update(cx, |view, cx| {
            view.state = TodoPlanLoadState::Failed(Rc::new(()));
            view.sync_feedback(window, cx);
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let focus = view.read(cx).toast_scope.focus().clone();
        focus.focus(window, cx);
    });
    let retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(retry, gpui::Modifiers::default());
    window.update(|window, cx| {
        assert!(matches!(view.read(cx).state, TodoPlanLoadState::Loading));
        assert!(
            view.read(cx).close_focus.contains_focused(window, cx),
            "Retry keeps focus in the work plan while it loads"
        );
    });
}
