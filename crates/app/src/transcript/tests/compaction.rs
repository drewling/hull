use super::*;

#[test]
fn saved_compaction_summary_stays_hidden_until_requested_and_keeps_its_commit_time() {
    let timestamp = hull_core::Timestamp::now();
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
    assert_eq!(compaction_summary_display_text(&summary, false), None);
    assert_eq!(
        compaction_summary_display_text(&summary, true),
        Some(summary_text.to_owned())
    );
    assert_eq!(message_text(&summary), summary_text);
    assert_eq!(
        compaction_divider_text(Some(timestamp), false),
        format!(
            "Context compacted · {}",
            crate::format::local_month_day_time(timestamp)
        )
    );
    assert_eq!(compaction_divider_text(None, false), "Context compacted");
    assert_eq!(
        compaction_divider_text(None, true),
        "Context compacted again"
    );
}

#[test]
fn adjacent_duplicate_compaction_divider_keeps_both_summary_texts() {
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
    assert_eq!(
        compaction_summary_display_text(rows[0].message().unwrap(), true),
        Some("Earlier conversation summary".to_owned())
    );
    assert_eq!(
        compaction_summary_display_text(rows[1].message().unwrap(), true),
        Some("Earlier conversation summary".to_owned())
    );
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
