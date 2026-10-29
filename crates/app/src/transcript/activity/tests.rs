use super::{RunId, SeatViewTarget, ToolActivityPhase, ToolActivitySnapshot, TranscriptView};
use crate::shell::runtime_data::RuntimeProjectData;
use hull_core::{AttemptId, CommandId, ProjectId, SeatId};
use hull_runtime::{Runtime, RuntimeCommand, Store};

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises ordered activity transitions on the mounted production consumer."
)]
fn activity_consumer_clears_terminal_unknown_and_mismatched_work(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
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
    for command in [
        RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Activity".into(),
            root: Some(scratch.path().to_owned()),
        },
        RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: seat_id,
            name: "Builder".into(),
            role: "implementer".into(),
        },
    ] {
        executor
            .block_on(runtime.submit(command))
            .expect("fixture command");
    }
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
        project,
        seat: seat_id,
        epoch: 1,
    };
    let (view, window) = cx.add_window_view(move |window, cx| {
        let focus = cx.focus_handle();
        TranscriptView::new(data, target, seat, focus, window, cx)
    });
    let run = RunId::new();
    let attempt = AttemptId::new();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.request_generation += 1;
            view.load_task = None;
            view.undo_task = None;
            view.run = Some(run);
            let generation = view.tool_activity_generation;
            let pending = ToolActivitySnapshot {
                run,
                attempt,
                sequence: 1,
                active_call_count: 0,
                phase: ToolActivityPhase::Pending,
            };
            view.apply_tool_activity_snapshot(target, run, generation, pending.clone(), cx);
            assert!(view.run_waiting());
            let active = ToolActivitySnapshot {
                sequence: 2,
                active_call_count: 1,
                phase: ToolActivityPhase::Active,
                ..pending.clone()
            };
            view.apply_tool_activity_snapshot(target, run, generation, active.clone(), cx);
            assert!(view.tool_activity_active());
            assert!(!view.run_waiting());
            // A delayed Pending snapshot must not overwrite newer actual tool activity.
            view.apply_tool_activity_snapshot(target, run, generation, pending, cx);
            assert!(view.tool_activity_active());
            // A stale task must not clear the current task's status.
            view.clear_tool_activity(target, run, generation.wrapping_add(1), cx);
            assert!(view.tool_activity_active());
            view.apply_tool_activity_snapshot(
                target,
                run,
                generation,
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
            view.apply_tool_activity_snapshot(target, run, generation, active.clone(), cx);
            view.clear_tool_activity(target, run, generation, cx);
            assert!(!view.tool_activity_active());
            assert!(!view.run_waiting());
            view.apply_tool_activity_snapshot(target, run, generation, active.clone(), cx);
            view.apply_tool_activity_snapshot(
                target,
                run,
                generation,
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
