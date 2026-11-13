use super::*;
use gpui::Modifiers;
use hull_core::{CommandId, RunId, RunState};
use hull_runtime::{Runtime, ShutdownMode, Store};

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
                command_id: CommandId::new(),
                project,
                seat,
                run,
                actor: hull_core::Actor::Seat(seat),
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
        SeatTodoView::new(initial, target, SeatAttention::None, window, cx)
    });
    window.condition(&view, |view, _| matches!(&view.state, TodoPlanLoadState::Ready(plan) if plan.items.first().is_some_and(|item| item.title == "First saved plan"))).await;
    let blocked_reads = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(data.clone(), &second_seat, window, cx)
        })
    });
    window.run_until_parked();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(data.clone(), &first_seat, window, cx)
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
        .create_project(CommandId::new(), project, "Todo plan", root.path())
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
            command_id: CommandId::new(),
            project,
            seat: target.seat,
            run,
            actor: hull_core::Actor::Seat(target.seat),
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
        SeatTodoView::new(data, target, SeatAttention::None, window, cx)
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
            command_id: CommandId::new(),
            project,
            seat: target.seat,
            run: next_run,
            actor: hull_core::Actor::Seat(target.seat),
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
