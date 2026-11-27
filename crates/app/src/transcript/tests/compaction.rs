use super::*;
use crate::seat_view::SeatViewTarget;
use hull_core::{ProjectId, Scope, SeatId, TaskId};
use hull_runtime::{CompactContextInput, RouteId, SeatMessageExecution};

#[gpui::test]
async fn saved_compaction_is_a_divider_without_summary_controls(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    use hull_runtime::testing::{ScriptedProvider, text_turn};
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = ScriptedProvider::new(vec![
        text_turn("Earlier response"),
        text_turn("Private compacted summary"),
    ])
    .with_input_tokens(500);
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let route = RouteId::from("host-wake-test");
    let scope = Scope::of_project(project);
    let runtime = executor.block_on(async {
        let runtime = crate::runtime_data::test_support::scripted_host_runtime(
            root.path(),
            std::sync::Arc::new(provider),
        )
        .await;
        runtime
            .create_project(project, "Compaction".into(), root.path().to_owned())
            .await
            .unwrap();
        runtime
            .create_seat(project, seat, "Builder".into(), "worker".into())
            .await
            .unwrap();
        runtime
            .create_work(hull_core::CreateWorkInput {
                task,
                scope,
                title: "Review history".into(),
                outcome: "Keep recent context".into(),
                done_condition: "Earlier response is recorded".into(),
                owner: seat,
            })
            .await
            .unwrap();
        let messages = vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Earlier request".into(),
            }],
        )];
        let input = runtime
            .write_work_execution_input_artifact(project, task, messages.clone())
            .await
            .unwrap();
        runtime
            .set_work_execution_input(project, task, 0, input)
            .await
            .unwrap();
        runtime
            .generate(
                seat,
                SeatMessageExecution {
                    run,
                    work: Some((scope, task)),
                    route: route.clone(),
                    max_output_tokens: None,
                },
                messages,
                None,
            )
            .await
            .unwrap();
        assert!(
            runtime
                .compact_context(CompactContextInput {
                    project,
                    seat,
                    route,
                    what_to_keep: None,
                    effort: None,
                    max_output_tokens: None,
                    cancellation: tokio_util::sync::CancellationToken::new(),
                })
                .await
                .unwrap()
                > 0
        );
        runtime
    });
    let page = executor
        .block_on(runtime.transcript_content_page(Some(project), run, None, 16, 4096))
        .unwrap();
    let summary = page
        .blocks
        .into_iter()
        .map(|block| block.message)
        .find(|message| message.covered_up_to().is_some())
        .unwrap();
    assert!(message_text(&summary).contains("Private compacted summary"));
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Compaction",
    );
    let host = data.host_data();
    let target = SeatViewTarget {
        project: Some(project),
        seat,
    };
    let selected_seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .into_iter()
        .find(|candidate| candidate.seat == seat)
        .unwrap();
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(
            host,
            target,
            "Builder".into(),
            Some(&selected_seat),
            window,
            cx,
        )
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
        .block_on(runtime.transcript_content_page(Some(project), run, None, 16, 4096))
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
