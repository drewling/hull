use super::*;
use hull_core::{RunId, RunState};
use hull_runtime::{Runtime, ShutdownMode, Store};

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

fn save_hull_step(store: &Store, seat: hull_core::SeatId, revision: u64, title: &str) {
    let run = RunId::new();
    store
        .begin_run(&hull_runtime::NewRun {
            id: run,
            target: hull_core::RunTarget::Host,
            seat,
            route_id: "fixture".into(),
            model: "fixture".into(),
        })
        .unwrap();
    store
        .replace_seat_todo_plan(hull_runtime::ReplaceSeatTodoPlanInput {
            seat,
            run,
            attempt: hull_core::AttemptId::FIRST,
            owner: seat,
            expected_revision: revision,
            content: hull_core::TodoPlanContent {
                items: vec![hull_core::TodoItem {
                    id: hull_core::TodoItemId::new(),
                    title: title.into(),
                    status: hull_core::TodoStatus::InProgress,
                    blocked_reason: None,
                }],
            },
        })
        .unwrap();
    store
        .finish_run(run, RunState::Completed, seat, None)
        .unwrap();
}

#[gpui::test]
async fn large_saved_plan_shows_its_first_page_without_changing_it(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (root, _store, runtime, _executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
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
    let (_root, _store, _runtime, _executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
    let target = SeatViewTarget {
        project: None,
        seat: hull_core::SeatId::new(),
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatTodoView::new(data.host_data(), target, SeatAttention::None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            matches!(view.state, TodoPlanLoadState::Failed)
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
            matches!(view.state, TodoPlanLoadState::Failed)
        })
        .await;
}

#[gpui::test]
async fn hull_plan_reads_and_refreshes_saved_steps(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, store, runtime, _executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
    let seat = runtime.hull_seat_id();
    save_hull_step(&store, seat, 0, "Hull saved step");
    let target = SeatViewTarget {
        project: None,
        seat,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatTodoView::new(data.host_data(), target, SeatAttention::None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
        if plan.items.first().is_some_and(|item| item.title == "Hull saved step"))
        })
        .await;
    save_hull_step(&store, seat, 1, "Updated Hull step");
    window.update(|window, cx| view.update(cx, |view, cx| view.refresh(window, cx)));
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
                if plan.items.first().is_some_and(|item| item.title == "Updated Hull step"))
        })
        .await;
    let long_title = "Implement the approved work plan and validate the result across light and dark appearances";
    save_hull_step(&store, seat, 2, long_title);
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
    assert!(title.size.height > px(WORK_PLAN_TITLE_LINE_HEIGHT + WORK_PLAN_TITLE_BOTTOM));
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
    let (_root, store, runtime, executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
    let project = data.project();
    let first = hull_core::SeatId::new();
    let second = hull_core::SeatId::new();
    for (seat, title) in [(first, "First saved plan"), (second, "Second saved plan")] {
        store.create_seat(project, seat, title, "worker").unwrap();
        let task = hull_core::TaskId::new();
        store.create_task(project, task, title, seat).unwrap();
        let run = RunId::new();
        store
            .begin_run(&hull_runtime::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat,
                route_id: "fixture".into(),
                model: "fixture".into(),
            })
            .unwrap();
        store
            .replace_seat_todo_plan(hull_runtime::ReplaceSeatTodoPlanInput {
                seat,
                run,
                attempt: hull_core::AttemptId::FIRST,
                owner: seat,
                expected_revision: 0,
                content: hull_core::TodoPlanContent {
                    items: vec![hull_core::TodoItem {
                        id: hull_core::TodoItemId::new(),
                        title: title.into(),
                        status: hull_core::TodoStatus::InProgress,
                        blocked_reason: None,
                    }],
                },
            })
            .unwrap();
        store
            .finish_run(run, RunState::Completed, seat, None)
            .unwrap();
    }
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
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let project = hull_core::ProjectId::new();
    let target = SeatViewTarget {
        project: Some(project),
        seat: hull_core::SeatId::new(),
    };
    store
        .create_project(project, "Todo plan", root.path())
        .unwrap();
    store
        .create_seat(project, target.seat, "Builder", "implementer")
        .unwrap();
    let task = hull_core::TaskId::new();
    store
        .create_task(project, task, "Refresh the visible todo plan", target.seat)
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(&hull_runtime::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat: target.seat,
            route_id: "test-route".into(),
            model: "test-model".into(),
        })
        .unwrap();
    store
        .replace_seat_todo_plan(hull_runtime::ReplaceSeatTodoPlanInput {
            seat: target.seat,
            run,
            attempt: hull_core::AttemptId::FIRST,
            owner: target.seat,
            expected_revision: 0,
            content: hull_core::TodoPlanContent {
                items: (0..40)
                    .map(|index| hull_core::TodoItem {
                        id: hull_core::TodoItemId::new(),
                        title: format!("Saved step {index}"),
                        status: if index == 0 {
                            hull_core::TodoStatus::InProgress
                        } else {
                            hull_core::TodoStatus::Pending
                        },
                        blocked_reason: None,
                    })
                    .collect(),
            },
        })
        .unwrap();
    store
        .finish_run(run, RunState::Completed, target.seat, None)
        .unwrap();
    let observer = store.clone();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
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

    let next_run = RunId::new();
    observer
        .begin_run(&hull_runtime::NewRun {
            id: next_run,
            target: hull_core::RunTarget::Project { project, task },
            seat: target.seat,
            route_id: "test-route".into(),
            model: "test-model".into(),
        })
        .unwrap();
    observer
        .replace_seat_todo_plan(hull_runtime::ReplaceSeatTodoPlanInput {
            seat: target.seat,
            run: next_run,
            attempt: hull_core::AttemptId::FIRST,
            owner: target.seat,
            expected_revision: 1,
            content: hull_core::TodoPlanContent {
                items: vec![hull_core::TodoItem {
                    id: hull_core::TodoItemId::new(),
                    title: "Refreshed saved step".into(),
                    status: hull_core::TodoStatus::InProgress,
                    blocked_reason: None,
                }],
            },
        })
        .unwrap();
    observer
        .finish_run(next_run, RunState::Completed, target.seat, None)
        .unwrap();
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

fn plan_test_target(
    store: &Store,
    runtime: &Runtime,
    executor: &tokio::runtime::Runtime,
    project: hull_core::ProjectId,
) -> (SeatViewTarget, hull_core::SeatView, hull_core::TaskId) {
    let seat = hull_core::SeatId::new();
    let task = hull_core::TaskId::new();
    store
        .create_seat(project, seat, "Builder", "worker")
        .unwrap();
    store
        .create_task(project, task, "Saved plan", seat)
        .unwrap();
    let seat_view = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .into_iter()
        .find(|view| view.seat == seat)
        .unwrap();
    (
        SeatViewTarget {
            project: Some(project),
            seat,
        },
        seat_view,
        task,
    )
}

fn save_hull_plan(
    store: &Store,
    target: (hull_core::ProjectId, hull_core::TaskId, hull_core::SeatId),
    expected_revision: u64,
    title_prefix: &str,
    item_count: usize,
) {
    let (project, task, seat) = target;
    let run = RunId::new();
    store
        .begin_run(&hull_runtime::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "fixture".into(),
            model: "fixture".into(),
        })
        .unwrap();
    let items = (0..item_count)
        .map(|index| hull_core::TodoItem {
            id: hull_core::TodoItemId::new(),
            title: format!("{title_prefix} {index}"),
            status: if index == 0 {
                TodoStatus::InProgress
            } else {
                TodoStatus::Pending
            },
            blocked_reason: None,
        })
        .collect();
    store
        .replace_seat_todo_plan(hull_runtime::ReplaceSeatTodoPlanInput {
            seat,
            run,
            attempt: hull_core::AttemptId::FIRST,
            owner: seat,
            expected_revision,
            content: hull_core::TodoPlanContent { items },
        })
        .unwrap();
    let message = hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: "Show the saved work plan".into(),
        }],
    );
    store
        .append_transcript(run, hull_core::AttemptId::FIRST, &message)
        .unwrap();
    store
        .finish_run(run, RunState::Completed, seat, None)
        .unwrap();
}

#[gpui::test]
async fn seat_todo_plan_fetches_more_only_after_the_user_requests_it(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, store, runtime, executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
    let project = data.project();
    let (target, _seat_view, task) = plan_test_target(&store, &runtime, &executor, project);
    save_hull_plan(&store, (project, task, target.seat), 0, "Page step", 20);
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        SeatTodoView::new(data.host_data(), target, SeatAttention::None, window, cx)
    });
    window.simulate_resize(gpui::size(gpui::px(760.0), gpui::px(480.0)));
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
                if plan.items.len() == hull_core::TODO_PLAN_PAGE_SIZE
                    && plan.next_cursor.is_some())
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let plan_position = window.update(|_, cx| view.read(cx).plan_scroll.bounds().center());
    window.simulate_event(gpui::ScrollWheelEvent {
        position: plan_position,
        delta: gpui::ScrollDelta::Lines(gpui::point(0.0, -60.0)),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let scroller = &view.read(cx).plan_scroll;
        let footer = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Load more saved steps"))
            .expect("wheel reveals the continuation");
        assert!(scroller.offset().y < gpui::px(0.0));
        assert!(footer.visible() && footer.bounds().bottom() <= scroller.bounds().bottom());
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: plan_position,
        delta: gpui::ScrollDelta::Lines(gpui::point(0.0, 60.0)),
        ..Default::default()
    });
    for _ in 0..4 {
        window.simulate_keystrokes("tab");
        if window.update(|window, cx| {
            view.read(cx)
                .continuation_focus
                .contains_focused(window, cx)
        }) {
            break;
        }
    }
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let footer = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Load more saved steps"))
            .expect("Tab reveals the continuation");
        assert!(
            view.read(cx)
                .continuation_focus
                .contains_focused(window, cx)
        );
        assert!(
            footer.visible()
                && footer.bounds().bottom() <= view.read(cx).plan_scroll.bounds().bottom()
        );
    });
    window.simulate_keystrokes("enter");
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
                if plan.items.len() == 16 && plan.next_cursor.is_some())
        })
        .await;
    window.update(|window, cx| {
        assert!(
            view.read(cx)
                .continuation_focus
                .contains_focused(window, cx)
        );
        assert!(view.read(cx).plan_scroll.offset().y < gpui::px(0.0));
    });
}

#[gpui::test]
async fn stale_todo_plan_cursor_clears_old_steps_until_refresh(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, store, runtime, executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
    let project = data.project();
    let (target, _seat_view, task) = plan_test_target(&store, &runtime, &executor, project);
    save_hull_plan(&store, (project, task, target.seat), 0, "Old step", 10);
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
    save_hull_plan(&store, (project, task, target.seat), 1, "New step", 10);
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.load_more(window, cx));
    });
    window
        .condition(&view, |view, _| {
            matches!(view.state, TodoPlanLoadState::Failed)
        })
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.refresh(window, cx));
    });
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
                if plan.items.first().is_some_and(|item| item.title == "New step 0"))
        })
        .await;
}
