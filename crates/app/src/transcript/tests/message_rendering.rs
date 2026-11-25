use super::*;

#[test]
fn display_text_labels_a_user_message_without_replacing_message_content() {
    let instruction = "The user selected Routine intent. Ask for a schedule.";
    let label = "Schedule request: Review support tickets monthly";
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: instruction.to_owned(),
        }],
    )
    .with_display_text(label.to_owned());

    assert_eq!(
        transcript_display_message(&message),
        Some(("You", label.to_owned()))
    );
    assert_eq!(message_text(&message), instruction);
}

#[test]
fn answered_question_displays_plain_answer_without_changing_model_context() {
    let instruction = "The user answered your earlier question for this task. Use this structured response to continue the same work:\n{\"question\":\"Which route?\",\"selected_option\":\"North\",\"response\":{\"kind\":\"choose\",\"value\":{\"value\":{\"kind\":\"text\",\"value\":\"North\"}}},\"note\":null}";
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: instruction.into(),
        }],
    );
    assert_eq!(
        transcript_display_message(&message),
        Some(("You", "North".into()))
    );
    assert_eq!(message_text(&message), instruction);
}

#[test]
fn answered_block_displays_written_answer_instead_of_internal_json() {
    let message = Message::new(MessageId::new(), Role::User, vec![ContentBlock::Text { text: "The user answered your earlier question for this task. Use this structured response to continue the same work:\n{\"question\":\"What now?\",\"selected_option\":\"Answer\",\"response\":{\"kind\":\"resolve_block\",\"value\":{\"answer\":\"Continue with the report\"}},\"note\":null}".into() }]);
    assert_eq!(
        transcript_display_message(&message),
        Some(("You", "Continue with the report".into()))
    );
}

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
    let optimistic = run_metadata_with_authored_message(run, Some(task), Some(prompt.clone()));
    assert_eq!(optimistic.user_messages, vec![prompt]);

    let refreshed = SeatTranscriptRun {
        run,
        state: Some(hull_core::RunState::Running),
        task: Some(task),
        user_messages: Vec::new(),
    };
    assert_eq!(merge_run_descriptor(&optimistic, &refreshed), optimistic);
}

#[test]
fn host_run_does_not_create_a_synthetic_prompt() {
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Hello".into(),
        }],
    );
    let metadata = run_metadata_with_authored_message(RunId::new(), None, Some(message));
    assert!(metadata.user_messages.is_empty());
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
                    integrity_commitment: None,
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
fn transcript_fences_preserve_unclosed_text_and_parse_tilde_crlf_blocks() {
    assert_eq!(
        transcript_segments("before\r\n~~~~rust\r\nline\r\n~~~~~\r\nafter\r\n"),
        vec![
            TranscriptSegment::Text("before\r\n".to_owned()),
            TranscriptSegment::Code {
                text: "line".to_owned(),
                language: Some("rust".to_owned())
            },
            TranscriptSegment::Text("after\r\n".to_owned()),
        ]
    );
    assert_eq!(
        transcript_segments(
            "```\nplain\n```\n```c++ extra\ncode\n```\n```rust\u{202e}spoof\ncode\n```"
        ),
        vec![
            TranscriptSegment::Code {
                text: "plain".into(),
                language: None
            },
            TranscriptSegment::Code {
                text: "code".into(),
                language: Some("c++".into())
            },
            TranscriptSegment::Code {
                text: "code".into(),
                language: None
            },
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
