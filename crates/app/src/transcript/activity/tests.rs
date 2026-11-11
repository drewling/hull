use super::{RunId, SeatViewTarget, ToolActivityPhase, ToolActivitySnapshot, TranscriptView};
use crate::runtime_data::RuntimeHost;
use hull_core::{AttemptId, SeatId};

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises ordered activity transitions on the mounted production consumer."
)]
fn activity_consumer_clears_terminal_unknown_and_mismatched_work(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let scratch = tempfile::tempdir().expect("scratch directory");
    let host = RuntimeHost::start_at(scratch.path().to_owned()).expect("host runtime");
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = cx.add_window_view(move |window, cx| {
        TranscriptView::new(data, target, "Hull".into(), window, cx)
    });
    let run = RunId::new();
    let attempt = AttemptId::FIRST;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.request_generation += 1;
            view.load_task = None;
            view.history_task = None;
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
