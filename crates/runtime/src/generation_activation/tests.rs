use super::{
    default_system_message, is_default_seat_system_message, transcript_without_builtin_prompt,
};
use crate::DEFAULT_SEAT_SYSTEM_PROMPT;
use hull_core::{ContentBlock, Message, MessageId, Role};

#[test]
fn builtin_prompt_filter_preserves_mixed_system_and_user_messages() {
    let mixed_system = Message::new(
        MessageId::new(),
        Role::System,
        vec![
            ContentBlock::Text {
                text: DEFAULT_SEAT_SYSTEM_PROMPT.to_owned(),
            },
            ContentBlock::Text {
                text: "Keep this separate system context".to_owned(),
            },
        ],
    );
    let mixed_user = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: DEFAULT_SEAT_SYSTEM_PROMPT.to_owned(),
        }],
    );

    let warning = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: "Hull instruction warning: project instructions (AGENTS.md) was truncated."
                .into(),
        }],
    );
    let history = [mixed_system.clone(), mixed_user.clone(), warning];
    let current = default_system_message(DEFAULT_SEAT_SYSTEM_PROMPT);
    let projected = transcript_without_builtin_prompt(&history);

    assert_ne!(current.id(), mixed_system.id());
    assert_eq!(projected.len(), 2);
    assert_eq!(projected[0].id(), mixed_system.id());
    assert_eq!(projected[1].id(), mixed_user.id());
    assert!(!is_default_seat_system_message(&mixed_system));
    assert!(!is_default_seat_system_message(&mixed_user));
}
