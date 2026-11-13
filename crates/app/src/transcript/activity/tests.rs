use super::{RunId, SeatViewTarget, ToolActivityPhase, ToolActivitySnapshot, TranscriptView};
use crate::runtime_data::RuntimeProjectData;
use hull_core::{AttemptId, CommandId, ProjectId, SeatId};
use hull_runtime::{Runtime, Store};

#[gpui::test]
fn switching_transcript_drops_the_previous_activity_subscription(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, _store, runtime, executor, data) =
        crate::runtime_data::test_support::decision_runtime_fixture();
    let project = data.project();
    let seat_id = SeatId::new();
    let seat = executor.block_on(async {
        runtime
            .create_seat(
                CommandId::new(),
                project,
                seat_id,
                "Builder".into(),
                "worker".into(),
            )
            .await
            .unwrap();
        runtime
            .seat_view_snapshot(project, 10)
            .await
            .unwrap()
            .seats
            .remove(0)
    });
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let host = data.host_data();
    let initial = host.clone();
    let (view, window) = cx.add_window_view(move |window, cx| {
        TranscriptView::new(initial, target, "Builder".into(), Some(&seat), window, cx)
    });
    let run = RunId::new();
    let subscription = runtime.prepare_tool_activity(run).unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.run = Some(run);
            view.watch_tool_activity(subscription, target, run, cx);
            view.set_target(
                host,
                SeatViewTarget {
                    project: None,
                    seat: SeatId::HULL_LEAD,
                },
                "Hull".into(),
                None,
                cx,
            );
        });
    });
    window.run_until_parked();
    assert!(
        runtime.prepare_tool_activity(run).is_ok(),
        "switch releases the old activity subscription"
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises ordered activity transitions on the mounted production consumer."
)]
fn activity_consumer_clears_terminal_unknown_and_mismatched_work(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let scratch = tempfile::tempdir().expect("scratch directory");
    let runtime = Runtime::new(
        Store::open(scratch.path().join("activity.sqlite")).expect("scratch store"),
        scratch.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("runtime without providers");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("executor");
    let project = ProjectId::new();
    let seat_id = SeatId::new();
    executor
        .block_on(runtime.create_project(
            CommandId::new(),
            project,
            "Activity".into(),
            scratch.path().to_owned(),
        ))
        .expect("fixture project");
    executor
        .block_on(runtime.create_seat(
            CommandId::new(),
            project,
            seat_id,
            "Builder".into(),
            "implementer".into(),
        ))
        .expect("fixture seat");
    let seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .expect("seat snapshot")
        .seats
        .into_iter()
        .next()
        .expect("seat");
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Activity");
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let (view, window) = cx.add_window_view(move |window, cx| {
        TranscriptView::new(
            data.host_data(),
            target,
            seat.display_name.clone(),
            Some(&seat),
            window,
            cx,
        )
    });
    let run = RunId::new();
    let attempt = AttemptId::FIRST;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            view.run = Some(run);
            let pending = ToolActivitySnapshot {
                run,
                attempt,
                sequence: 1,
                active_call_count: 0,
                phase: ToolActivityPhase::Pending,
            };
            view.apply_tool_activity_snapshot(target, run, pending.clone(), cx);
            assert!(view.run_waiting());
            let active = ToolActivitySnapshot {
                sequence: 2,
                active_call_count: 1,
                phase: ToolActivityPhase::Active,
                ..pending.clone()
            };
            view.apply_tool_activity_snapshot(target, run, active.clone(), cx);
            assert!(view.tool_activity_active());
            assert!(!view.run_waiting());
            // A delayed Pending snapshot must not overwrite newer actual tool activity.
            view.apply_tool_activity_snapshot(target, run, pending, cx);
            assert!(view.tool_activity_active());
            view.apply_tool_activity_snapshot(
                target,
                run,
                ToolActivitySnapshot {
                    sequence: 3,
                    active_call_count: 0,
                    phase: ToolActivityPhase::Finished,
                    ..active.clone()
                },
                cx,
            );
            assert!(!view.tool_activity_active());
            assert!(!view.run_waiting());
            view.apply_tool_activity_snapshot(target, run, active.clone(), cx);
            view.clear_tool_activity(target, run, cx);
            assert!(!view.tool_activity_active());
            assert!(!view.run_waiting());
            view.apply_tool_activity_snapshot(target, run, active.clone(), cx);
            view.apply_tool_activity_snapshot(
                target,
                run,
                ToolActivitySnapshot {
                    run: RunId::new(),
                    sequence: 4,
                    ..active
                },
                cx,
            );
            assert!(!view.tool_activity_active());
            assert!(!view.run_waiting());
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
}
