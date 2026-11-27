use super::*;
use crate::seat_view::SeatViewTarget;
use hull_core::{RunState, RunTarget, SeatId};
use hull_runtime::NewRun;

#[gpui::test]
async fn saved_compaction_is_a_divider_without_summary_controls(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = hull_runtime::Store::open(root.path().join("hull.sqlite")).unwrap();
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
    let original = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Earlier request".into(),
        }],
    );
    let summary = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Private compacted summary".into(),
        }],
    )
    .with_covered_up_to(original.id());
    store
        .append_transcript(run, AttemptId::FIRST, &original)
        .unwrap();
    store
        .append_transcript(run, AttemptId::FIRST, &summary)
        .unwrap();
    store
        .finish_run(run, RunState::Completed, SeatId::HULL_LEAD, None)
        .unwrap();
    drop(store);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root.path()))
        .unwrap();
    let host = crate::runtime_data::test_support::host_without_projects(
        runtime.clone(),
        executor.handle().clone(),
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(host, target, "Hull".into(), None, window, cx)
    });
    window
        .condition(&view, |view, _| {
            view.rows
                .iter()
                .any(|row| row.message().id() == summary.id())
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Context compacted"))
        }));
        assert!(!snapshots.iter().any(|item| {
            item.label().is_some_and(|label| {
                label.contains("compaction summary") || label.contains("Saved conversation summary")
            })
        }));
    });
    let saved = executor
        .block_on(runtime.transcript_content_page(None, run, None, 16, 4096))
        .unwrap();
    assert!(
        saved.blocks.iter().any(|entry| entry.message == summary),
        "the internal compaction summary remains durable"
    );
}

#[test]
fn compaction_checkpoint_keeps_the_saved_summary_out_of_message_display() {
    let summary_text = "Earlier conversation summary";
    let summary = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: summary_text.to_owned(),
        }],
    )
    .with_covered_up_to(MessageId::new());
    assert_eq!(transcript_display_message(&summary), None);
    assert_eq!(message_text(&summary), summary_text);
    assert_eq!(compaction_divider_text(None, false), "Context compacted");
    assert_eq!(
        compaction_divider_text(None, true),
        "Context compacted again"
    );
}

#[test]
fn adjacent_duplicate_compaction_has_only_one_divider() {
    let run = RunId::new();
    let covered_up_to = MessageId::new();
    let make_summary_row = |sequence| {
        let mut block = transcript_block(sequence, "Earlier conversation summary");
        block.message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Earlier conversation summary".to_owned(),
            }],
        )
        .with_covered_up_to(covered_up_to);
        TranscriptRow {
            run,
            kind: TranscriptRowKind::Block(block),
        }
    };
    let rows = vec![make_summary_row(1), make_summary_row(2)];
    assert!(!is_duplicate_compaction_divider(&rows, 0));
    assert!(is_duplicate_compaction_divider(&rows, 1));
    assert_eq!(compaction_divider(&rows, 0), CompactionDivider::First);
    assert_eq!(compaction_divider(&rows, 1), CompactionDivider::Hidden);
}

#[test]
fn successive_compactions_in_one_run_say_again_but_a_new_run_starts_over() {
    let summary_row = |run, sequence| {
        let mut block = transcript_block(sequence, "Earlier conversation summary");
        block.message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Earlier conversation summary".to_owned(),
            }],
        )
        .with_covered_up_to(MessageId::new());
        TranscriptRow {
            run,
            kind: TranscriptRowKind::Block(block),
        }
    };
    let (run, other_run) = (RunId::new(), RunId::new());
    let rows = vec![
        summary_row(run, 1),
        summary_row(run, 2),
        summary_row(other_run, 1),
    ];
    assert_eq!(compaction_divider(&rows, 0), CompactionDivider::First);
    assert_eq!(compaction_divider(&rows, 1), CompactionDivider::Again);
    assert_eq!(compaction_divider(&rows, 2), CompactionDivider::First);
}
