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
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let project = hull_core::ProjectId::new();
    store
        .create_project(
            project,
            "Test project",
            &root.path().canonicalize().unwrap(),
        )
        .unwrap();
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
    drop(store);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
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
        .create_project(project, "Todo plan", &root.path().canonicalize().unwrap())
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
    drop(store);
    let item = hull_core::TodoItem {
        id: hull_core::TodoItemId::new(),
        title: "Refreshed saved step".into(),
        status: hull_core::TodoStatus::InProgress,
        blocked_reason: None,
    };
    use hull_runtime::testing::{ScriptedProvider, text_turn, tool_calls_turn};
    let provider = std::sync::Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[(
            "refresh-plan",
            "todo",
            serde_json::json!({"action": "replace", "expected_revision": 1, "items": [item]}),
        )]),
        text_turn("Plan refreshed"),
    ]));
    let runtime = executor.block_on(async {
        let runtime =
            crate::runtime_data::test_support::scripted_host_runtime(root.path(), provider).await;
        runtime.pin_project_roots().await.unwrap();
        runtime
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

    executor.block_on(async {
        use hull_core::{ContentBlock, CreateWorkInput, Message, MessageId, Role, Scope, TaskId};
        let task = TaskId::new();
        let scope = Scope::of_project(project);
        runtime
            .create_work(CreateWorkInput {
                task,
                scope,
                title: "Refresh the visible todo plan".into(),
                outcome: "Save the revised plan".into(),
                done_condition: "The revised plan is visible".into(),
                owner: target.seat,
            })
            .await
            .unwrap();
        let messages = vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Refresh the saved plan".into(),
            }],
        )];
        let artifact = runtime
            .write_work_execution_input_artifact(project, task, messages.clone())
            .await
            .unwrap();
        runtime
            .set_work_execution_input(project, task, 0, artifact)
            .await
            .unwrap();
        runtime
            .generate(
                target.seat,
                hull_runtime::SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((scope, task)),
                    route: hull_runtime::RouteId::from("host-wake-test"),
                    max_output_tokens: None,
                },
                messages,
                None,
            )
            .await
            .unwrap();
    });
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
    use hull_core::{ContentBlock, Message, MessageId, Role, Scope, TaskId};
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
    let save_plan = || {
        executor.block_on(async {
            let task = TaskId::new();
            let scope = Scope::of_project(project);
            runtime
                .create_work(hull_core::CreateWorkInput {
                    task,
                    scope,
                    title: "Saved plan".into(),
                    outcome: "Update plan".into(),
                    done_condition: "Plan persisted".into(),
                    owner: seat,
                })
                .await
                .unwrap();
            let messages = vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Save the work plan".into(),
                }],
            )];
            let artifact = runtime
                .write_work_execution_input_artifact(project, task, messages.clone())
                .await
                .unwrap();
            runtime
                .set_work_execution_input(project, task, 0, artifact)
                .await
                .unwrap();
            runtime
                .generate(
                    seat,
                    hull_runtime::SeatMessageExecution {
                        run: RunId::new(),
                        work: Some((scope, task)),
                        route: hull_runtime::RouteId::from("host-wake-test"),
                        max_output_tokens: None,
                    },
                    messages,
                    None,
                )
                .await
                .unwrap();
        })
    };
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
