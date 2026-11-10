use super::*;
use crate::{runtime_data::RuntimeHost, seat_view::SeatViewTarget};
use hull_core::{RunTarget, SeatId};
use hull_runtime::{NewRun, Store};

#[gpui::test]
fn hull_lead_history_shows_project_free_transcript(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let run = RunId::new();
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "Host response".into(),
                }],
            ),
        )
        .unwrap();
    drop(store);
    let host = RuntimeHost::start_at(root.path().to_owned()).unwrap();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let data = host.data();
    let (view, window) =
        test_cx.add_window_view(move |_, cx| TranscriptView::new(data, target, "Hull".into(), cx));
    for _ in 0..10_000 {
        window.run_until_parked();
        if window.update(|_, cx| !view.read(cx).rows.is_empty() || view.read(cx).error.is_some()) {
            break;
        }
        std::thread::yield_now();
    }
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.error.is_none(), "history load failed: {:?}", view.error);
        assert!(view.rows.iter().any(|row| matches!(&row.kind, TranscriptRowKind::Block(block)
            if block.message.content().iter().any(|content| matches!(content, ContentBlock::Text { text } if text == "Host response")))));
    });
}
