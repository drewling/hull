use super::*;

#[test]
fn started_new_work_prompt_survives_an_empty_history_refresh() {
    let run = RunId::new();
    let task = TaskId::new();
    let prompt = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Write the requested file".to_owned(),
        }],
    );
    let optimistic = run_metadata_with_authored_message(run, task, Some(prompt.clone()));
    assert_eq!(optimistic.user_messages, vec![prompt]);

    let refreshed = SeatTranscriptRun {
        run,
        task,
        user_messages: Vec::new(),
    };
    assert_eq!(merge_run_descriptor(&optimistic, &refreshed), optimistic);
}

#[test]
fn transcript_text_keeps_multiline_content_and_marks_non_text_blocks() {
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![
            ContentBlock::Text {
                text: "first line\nsecond line".to_owned(),
            },
            ContentBlock::Image {
                artifact: hull_core::ArtifactRef {
                    path: hull_core::ProjectRelativePath::new("images/test.png")
                        .expect("valid project-relative path"),
                    content_hash: hull_core::ContentHash::sha256(b"image"),
                    media_type: Some("image/png".to_owned()),
                },
            },
        ],
    );
    assert_eq!(
        message_text(&message),
        "first line\nsecond line\nImage attachment"
    );
}

#[test]
fn session_start_context_is_redacted_only_in_the_transcript_display_copy() {
    let context = "Context from SessionStart hooks:\nHOOK_SECRET_CONTEXT_MARKER\nKeep this line";
    let message = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: context.to_owned(),
        }],
    );

    assert_eq!(
        message_text(&message),
        "Context from SessionStart hooks:\n[redacted sensitive hook output]\nKeep this line"
    );
    assert!(matches!(
        &message.content()[0],
        ContentBlock::Text { text } if text == context
    ));
}

#[test]
fn transcript_fences_preserve_unclosed_text_and_parse_tilde_crlf_blocks() {
    assert_eq!(
        transcript_segments("before\r\n~~~~rust\r\nline\r\n~~~~~\r\nafter\r\n"),
        vec![
            TranscriptSegment::Text("before\r\n".to_owned()),
            TranscriptSegment::Code("line".to_owned()),
            TranscriptSegment::Text("after\r\n".to_owned()),
        ]
    );
    assert_eq!(
        transcript_segments("plain\n```rust\nnot closed"),
        vec![TranscriptSegment::Text(
            "plain\n```rust\nnot closed".to_owned()
        )]
    );
}

#[test]
fn transcript_truncation_notice_only_appears_when_more_entries_exist() {
    assert_eq!(transcript_truncation_notice(false), None);
    assert_eq!(
        transcript_truncation_notice(true),
        Some("More transcript entries are available.")
    );
}

#[test]
fn active_run_mark_only_appears_before_output_during_an_active_run() {
    assert!(should_show_active_run_waiting(
        ActiveRunWaitingState::WaitingForOutput
    ));
    for state in [
        ActiveRunWaitingState::NoRun,
        ActiveRunWaitingState::NotWaiting,
        ActiveRunWaitingState::HasOutput,
        ActiveRunWaitingState::UsingTool,
    ] {
        assert!(!should_show_active_run_waiting(state));
    }
}
