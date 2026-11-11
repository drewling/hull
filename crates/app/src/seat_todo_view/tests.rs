use super::*;
use gpui::Modifiers;
use hull_core::{CommandId, QueueItemId, RunId, RunState};
use hull_runtime::{Runtime, ShutdownMode, Store};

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
    let target = SeatViewTarget {
        project: hull_core::ProjectId::new(),
        seat: hull_core::SeatId::new(),
    };
    store
        .create_project(CommandId::new(), target.project, "Todo plan", root.path())
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            target.project,
            target.seat,
            "Builder",
            "implementer",
        )
        .unwrap();
    let task = hull_core::TaskId::new();
    store
        .create_task(
            CommandId::new(),
            target.project,
            task,
            "Refresh the visible todo plan",
            QueueItemId::new(),
            target.seat,
        )
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(&hull_runtime::NewRun {
            id: run,
            target: hull_core::RunTarget::Project {
                project: target.project,
                task,
            },
            seat: target.seat,
            route_id: "test-route".into(),
            model: "test-model".into(),
        })
        .unwrap();
    store
        .replace_seat_todo_plan(hull_runtime::ReplaceSeatTodoPlanInput {
            command_id: CommandId::new(),
            project: target.project,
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
        .finish_run(
            CommandId::new(),
            run,
            RunState::Completed,
            target.seat,
            None,
        )
        .unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        target.project,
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

    let plan = |revision, title: &str| hull_core::TodoPlan {
        project: target.project,
        seat: target.seat,
        revision,
        items: vec![hull_core::TodoItem {
            id: hull_core::TodoItemId::new(),
            title: title.to_owned(),
            status: hull_core::TodoStatus::InProgress,
            blocked_reason: None,
        }],
    };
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
        view.update(cx, |view, cx| {
            view.apply_projection(target, Ok(plan(2, "Refreshed saved step")), window, cx);
        });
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
