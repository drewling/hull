use super::*;

#[test]
fn loaded_work_prompt_survives_an_empty_history_refresh() {
    let run = RunId::new();
    let task = TaskId::new();
    let prompt = Message::from_text(Role::User, "Write the requested file");
    let started_at = hull_core::Timestamp::now();
    let loaded = SeatTranscriptRun {
        run,
        state: Some(hull_core::RunState::Running),
        error: None,
        task: Some(task),
        user_messages: vec![prompt],
        started_at,
        fresh_start: None,
        shell_completion_source: None,
    };

    let refreshed = SeatTranscriptRun {
        run,
        state: Some(hull_core::RunState::Running),
        error: None,
        task: Some(task),
        user_messages: Vec::new(),
        started_at,
        fresh_start: None,
        shell_completion_source: None,
    };
    assert_eq!(merge_run_descriptor(&loaded, &refreshed), loaded);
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
fn saved_instruction_layer_is_hidden_and_the_typed_message_is_shown() {
    let layer = "<hull-command name=\"/aside\" source=\"user\" path=\"/Users/x/SKILL.md\">\nSkill body\n</hull-command>";
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![
            ContentBlock::Text {
                text: layer.to_owned(),
            },
            ContentBlock::Text {
                text: "/aside check the site".to_owned(),
            },
        ],
    );
    let message = message.with_display_text("/aside check the site".to_owned());
    assert_eq!(
        transcript_display_message(&message).map(|(_, text)| text),
        Some("/aside check the site".to_owned())
    );
}
