use super::*;
use crate::runtime_data::test_support::generate_saved_plan;
use hull_core::RunId;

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
async fn scrolling_work_plan_loads_next_page_without_a_button(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = std::sync::Arc::new(hull_runtime::testing::ScriptedProvider::new(
        plan_turns(0, (0..10).map(|i| format!("Step {i}"))).into(),
    ));
    let runtime = executor.block_on(crate::runtime_data::test_support::scripted_host_runtime(
        root.path(),
        provider,
    ));
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    executor.block_on(async {
        runtime
            .create_project(project, "Test project".into(), root.path().to_owned())
            .await
            .unwrap();
        runtime
            .create_seat(project, seat, "Builder".into(), "worker".into())
            .await
            .unwrap();
        generate_saved_plan(&runtime, project, seat, RunId::new()).await;
    });
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Test project");
    let target = SeatViewTarget {
        project: Some(project),
        seat,
    };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        SeatTodoView::new(data.host_data(), target, SeatAttention::None, window, cx)
    });
    window.simulate_resize(gpui::size(px(760.), px(480.)));
    window.condition(&view, |view, _| matches!(&view.state, TodoPlanLoadState::Ready(plan) if plan.items.len() == hull_core::TODO_PLAN_PAGE_SIZE)).await;
    let position = window.update(|window, cx| {
        view.update(cx, |view, cx| view.set_popup_open(true, window, cx));
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !items.iter().any(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Showing ") || label.ends_with(" done"))
            }),
            "a partial plan must not show pagination or completion counts"
        );
        view.read(cx).plan_scroll.bounds().center()
    });
    window.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.condition(&view, |view, _| matches!(&view.state, TodoPlanLoadState::Ready(plan) if plan.items.len() == 10 && plan.next_cursor.is_none())).await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("0 of 10 done"))
        );
    });
}

#[gpui::test]
async fn failed_work_plan_page_waits_for_explicit_toast_retry(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::ToastWindowExt as _;
    use std::{cell::RefCell, rc::Rc};
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let seat = hull_core::SeatId::new();
    let target = SeatViewTarget {
        project: None,
        seat,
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
    let _blocked_reads =
        crate::runtime_data::test_support::occupy_host_read_slots(&data.host_data(), window).await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task.take();
            view.expanded = true;
            view.state = TodoPlanLoadState::Ready(TodoPlanPages {
                items: Vec::new(),
                total_items: 1,
                next_cursor: Some(hull_core::TodoPlanCursor {
                    project: None,
                    seat,
                    revision: 1,
                    offset: 1,
                }),
                loading_more: false,
                continuation_error: Some(Rc::new(())),
            });
            view.set_popup_open(true, window, cx);
        });
        for _ in 0..3 {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
        }
        assert!(
            view.read(cx).load_task.is_none(),
            "scroll must not retry a failed page"
        );
        assert_eq!(window.toasts(cx).len(), 1);
        view.update(cx, |view, cx| view.set_popup_open(false, window, cx));
        assert!(view.read(cx).load_task.is_none(), "closing must not retry");
        view.update(cx, |view, cx| view.set_popup_open(true, window, cx));
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        assert_eq!(
            window.toasts(cx).len(),
            1,
            "reopening restores guarded Retry"
        );
        assert!(
            view.read(cx).load_task.is_none(),
            "reopening must not retry"
        );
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
    window.update(|_, cx| {
        assert!(matches!(&view.read(cx).state, TodoPlanLoadState::Ready(plan) if plan.loading_more))
    });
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
        view.update(cx, |view, cx| view.refresh(window, cx));
    });
    window
        .condition(&view, |view, _| {
            matches!(&view.state, TodoPlanLoadState::Ready(plan)
                if plan.items.first().is_some_and(|item| item.title == "New step 0"))
        })
        .await;
}
