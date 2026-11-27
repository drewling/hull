use super::*;
use crate::seat_view::SeatViewTarget;
use hull_core::{RunTarget, SeatId};
use hull_runtime::NewRun;

const WARNING: &str =
    "Hook configuration diagnostic from project hooks.json: hook configuration is not valid JSON";
const CHANGED: &str =
    "Hook diagnostic from project hooks.json: hook configuration must contain a hooks object";

async fn assert_history(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
    older: RunId,
    newer: RunId,
) {
    window
        .condition(view, |view, _| {
            view.rows.iter().filter(|row| row.run == newer).count() == 3
        })
        .await;
    window.update(|_, cx| view.update(cx, |view, cx| view.request_older_run(cx)));
    window
        .condition(view, |view, _| {
            view.rows.iter().filter(|row| row.run == older).count() == 2
        })
        .await;
    window.update(|_, cx| {
        view.read_with(cx, |view, _| {
            let texts: Vec<_> = view
                .rows
                .iter()
                .map(|row| message_text(row.message()))
                .collect();
            assert_eq!(texts, vec![WARNING, WARNING, WARNING, CHANGED, WARNING]);
        })
    });
}

#[gpui::test]
async fn transcript_keeps_recorded_hook_warnings_across_runs(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = hull_runtime::Store::open(root.path().join("hull.sqlite")).unwrap();
    let older = RunId::new();
    let newer = RunId::new();
    for (run, texts) in [
        (older, vec![WARNING, WARNING]),
        (newer, vec![WARNING, CHANGED, WARNING]),
    ] {
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Host,
                seat: SeatId::HULL_LEAD,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        for text in texts {
            store
                .append_transcript(
                    run,
                    AttemptId::FIRST,
                    &Message::new(
                        MessageId::new(),
                        Role::HookNote,
                        vec![ContentBlock::Text { text: text.into() }],
                    ),
                )
                .unwrap();
        }
        store
            .finish_run(run, hull_core::RunState::Completed, SeatId::HULL_LEAD, None)
            .unwrap();
    }
    drop(store);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root.path()))
        .unwrap();
    let host = crate::runtime_data::test_support::host_without_projects(
        runtime,
        executor.handle().clone(),
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host, target, "Hull".into(), None, window, cx)
    });
    assert_history(window, &view, older, newer).await;
}
