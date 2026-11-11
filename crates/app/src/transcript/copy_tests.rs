use super::{
    TranscriptCopyTarget, TranscriptMessageBlock, TranscriptMessageKey, TranscriptRow,
    TranscriptRowKind, TranscriptView,
};
use crate::{runtime_data::RuntimeHost, seat_view::SeatViewTarget};
use hull_core::{ContentBlock, Message, MessageId, Role, RunId, SeatId};

use std::time::Duration;

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises both rendered copy actions and their feedback lifetime."
)]
fn message_and_code_copy_keep_the_latest_feedback(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let directory = tempfile::tempdir().unwrap();
    let host = RuntimeHost::start_at(directory.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let body = "Before\n```rust\nlet value = 42;\n```\nAfter";
    let clock = test_cx.executor();
    let run = RunId::new();
    let key = TranscriptMessageKey::Block { run, sequence: 1 };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let mut view = TranscriptView::new(data, target, "Hull".into(), window, cx);
        view.request_generation += 1;
        view.load_task = None;
        view.history_task = None;
        view.error = None;
        view.run = Some(run);
        view.rows = vec![TranscriptRow {
            run,
            kind: TranscriptRowKind::Block(TranscriptMessageBlock {
                sequence: 1,
                message: Message::new(
                    MessageId::new(),
                    Role::Assistant,
                    vec![ContentBlock::Text { text: body.into() }],
                ),
                committed_at: None,
            }),
        }];
        view.list.reset(view.rows.len());
        view
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let message_id: &'static str =
        Box::leak(format!("transcript-message-copy-{}", key.suffix()).into_boxed_str());
    let message = window
        .debug_bounds(message_id)
        .expect("message copy is visible");
    window.simulate_click(message.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(body)
        );
        assert_eq!(
            view.read(cx).copied_target,
            Some(TranscriptCopyTarget::Message(key))
        );
    });
    clock.advance_clock(Duration::from_millis(1000));
    let code_id: &'static str =
        Box::leak(format!("transcript-code-copy-{}-0", key.suffix()).into_boxed_str());
    let code = window.debug_bounds(code_id).expect("code copy is visible");
    window.simulate_click(code.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("let value = 42;")
        );
        assert_eq!(
            view.read(cx).copied_target,
            Some(TranscriptCopyTarget::Code {
                message: key,
                index: 0
            })
        );
    });
    clock.advance_clock(Duration::from_millis(600));
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).copied_target,
            Some(TranscriptCopyTarget::Code {
                message: key,
                index: 0
            })
        );
    });
    clock.advance_clock(Duration::from_millis(1000));
    window.update(|_, cx| assert_eq!(view.read(cx).copied_target, None));
}
