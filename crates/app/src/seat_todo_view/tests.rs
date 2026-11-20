use super::*;
use gpui::Modifiers;
use hull_core::{CommandId, RunId, RunState};
use hull_runtime::{Runtime, ShutdownMode, Store};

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
async fn oversized_saved_plan_explains_why_it_cannot_be_shown_without_changing_it(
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
    assert!(json.len() > hull_core::MAX_TODO_PLAN_SERIALIZED_BYTES);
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
            matches!(view.state, TodoPlanLoadState::Failed(_))
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label()
                    == Some("This saved plan is too large to show. It remains saved."))
        );
    });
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
            matches!(view.state, TodoPlanLoadState::Failed(_))
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some("The saved plan could not be read."))
        );
    });
}

#[gpui::test]
async fn hull_plan_reads_saved_steps_and_expands_from_the_keyboard(
    test_cx: &mut gpui::TestAppContext,
) {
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
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        // The full shell handles Tab; this isolated view has no shell.
        window.focus_next(cx);
        window.draw(cx).clear(cx);
    });
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some("Collapse work plan"))
        );
    });
    save_hull_step(&store, seat, 1, "Updated Hull step");
    window.update(|window, cx| view.update(cx, |view, cx| view.refresh(window, cx)));
    window
        .condition(&view, |view, _| {
            view.expanded
                && matches!(&view.state, TodoPlanLoadState::Ready(plan)
            if plan.items.first().is_some_and(|item| item.title == "Updated Hull step"))
        })
        .await;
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
        store
            .create_seat(CommandId::new(), project, seat, title, "worker")
            .unwrap();
        let task = hull_core::TaskId::new();
        store
            .create_task(CommandId::new(), project, task, title, seat)
            .unwrap();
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
    reason = "Exercises persisted loading, user expansion and projection refresh in one mounted view."
)]
async fn expanded_seat_plan_refresh_keeps_the_expansion_and_new_plan_data(
    test_cx: &mut gpui::TestAppContext,
) {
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
        .create_seat(
            CommandId::new(),
            project,
            target.seat,
            "Builder",
            "implementer",
        )
        .unwrap();
    let task = hull_core::TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Refresh the visible todo plan",
            target.seat,
        )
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
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let toggle = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| snapshot.label() == Some("Expand work plan"))
            .expect("the loading plan has an accessible expand action")
            .bounds()
    });
    window.simulate_click(toggle.center(), Modifiers::default());
    window
        .condition(&view, |view, _| {
            matches!(view.state, TodoPlanLoadState::Ready(_))
        })
        .await;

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
        window.simulate_next_frame(cx);
        window.simulate_next_frame(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            matches!(&view.read(cx).state, TodoPlanLoadState::Ready(plan)
            if plan.items[0].title == "Saved step 0")
        );
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|snapshot| { snapshot.label() == Some("Collapse work plan") })
        );
        view.update(cx, |view, cx| view.refresh(window, cx));
    });
    window.condition(&view, |view, _| matches!(&view.state, TodoPlanLoadState::Ready(plan) if plan.items[0].title == "Refreshed saved step")).await;
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|snapshot| snapshot.label() == Some("Collapse work plan")),
            "refresh must preserve the expanded plan action"
        );
        assert!(
            matches!(&view.read(cx).state, TodoPlanLoadState::Ready(plan)
            if plan.items[0].title == "Refreshed saved step")
        );
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

fn save_hull_plan(
    store: &Store,
    seat: hull_core::SeatId,
    expected_revision: u64,
    title_prefix: &str,
    item_count: usize,
) {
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
    store
        .finish_run(run, RunState::Completed, seat, None)
        .unwrap();
}

#[expect(
    clippy::too_many_lines,
    reason = "The test drives the explicit page action and verifies the complete canonical plan."
)]
#[gpui::test]
async fn seat_todo_plan_fetches_more_only_after_the_user_requests_it(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, store, runtime, _executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
    let seat = runtime.hull_seat_id();
    save_hull_plan(&store, seat, 0, "Page step", 10);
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
                if plan.items.len() == hull_core::TODO_PLAN_PAGE_SIZE
                    && plan.total_items == 10
                    && plan.next_cursor.is_some())
        })
        .await;
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(
            matches!(&view.read(cx).state, TodoPlanLoadState::Ready(plan)
            if plan.items.len() == hull_core::TODO_PLAN_PAGE_SIZE)
        );
    });
    let expand = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| snapshot.label() == Some("Expand work plan"))
            .expect("saved plan has an expand action")
            .bounds()
    });
    window.simulate_click(expand.center(), Modifiers::default());
    window.condition(&view, |view, _| view.expanded).await;
    let load_more = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| snapshot.label() == Some("Load more saved steps"))
            .expect("the next page has an explicit action")
            .bounds()
    });
    window.simulate_click(load_more.center(), Modifiers::default());
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
                if plan.items.len() == 10 && plan.next_cursor.is_none())
        })
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        let TodoPlanLoadState::Ready(plan) = &view.state else {
            panic!("the full saved plan is ready");
        };
        assert_eq!(
            plan.items.last().map(|item| item.title.as_str()),
            Some("Page step 9")
        );
    });
}

#[expect(
    clippy::too_many_lines,
    reason = "The test drives a stale cursor through the view and verifies explicit refresh behavior."
)]
#[gpui::test]
async fn stale_todo_plan_cursor_clears_old_steps_until_refresh(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, store, runtime, _executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
    let seat = runtime.hull_seat_id();
    save_hull_plan(&store, seat, 0, "Old step", 10);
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
                if plan.items.len() == hull_core::TODO_PLAN_PAGE_SIZE && plan.next_cursor.is_some())
        })
        .await;
    let expand = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| snapshot.label() == Some("Expand work plan"))
            .expect("saved plan has an expand action")
            .bounds()
    });
    window.simulate_click(expand.center(), Modifiers::default());
    window.condition(&view, |view, _| view.expanded).await;
    save_hull_plan(&store, seat, 1, "New step", 10);
    let load_more = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| snapshot.label() == Some("Load more saved steps"))
            .expect("the next page has an explicit action")
            .bounds()
    });
    window.simulate_click(load_more.center(), Modifiers::default());
    window
        .condition(&view, |view, _| {
            matches!(view.state, TodoPlanLoadState::Changed)
        })
        .await;
    let refresh = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| snapshot.label() == Some("Refresh changed saved plan"))
            .expect("a changed plan offers an explicit refresh")
            .bounds()
    });
    window.simulate_click(refresh.center(), Modifiers::default());
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
                if plan.items.first().is_some_and(|item| item.title == "New step 0")
                    && plan.revision == 2)
        })
        .await;
}
