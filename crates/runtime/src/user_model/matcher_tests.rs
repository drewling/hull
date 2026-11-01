use super::{ConversationMessage, MessageRole, extract_behavior_pairs, is_decision_proposal};

#[test]
fn proposal_matcher_recognizes_choice_and_action_language() {
    assert!(is_decision_proposal("I recommend option B."));
    assert!(is_decision_proposal("Would you like me to schedule it?"));
    assert!(!is_decision_proposal("The recommendation was documented."));
    assert!(!is_decision_proposal("An ordinary declarative statement."));
}

#[test]
fn pairing_requires_the_immediately_preceding_assistant_proposal() {
    let messages = [
        ConversationMessage::new(MessageRole::Assistant, "Would you like option A?"),
        ConversationMessage::new(MessageRole::User, "Yes, choose A.")
            .with_timestamp("2026-10-23T19:00:00Z"),
        ConversationMessage::new(MessageRole::Assistant, "I recommend option B."),
        ConversationMessage::new(MessageRole::Tool, "Tool result is not user evidence."),
        ConversationMessage::new(MessageRole::User, "Do this too."),
    ];

    let pairs = extract_behavior_pairs(&messages);

    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].proposal(), "Would you like option A?");
    assert_eq!(pairs[0].reply(), "Yes, choose A.");
    assert_eq!(pairs[0].timestamp(), "2026-10-23T19:00:00Z");
}

#[test]
fn pairing_ignores_relay_and_automation_rows_as_evidence() {
    let messages = [
        ConversationMessage::new(MessageRole::Assistant, "I recommend a local choice."),
        ConversationMessage::new(MessageRole::User, "From: seat@example.test\nquoted relay")
            .with_timestamp("2026-10-23T19:00:00Z"),
        ConversationMessage::new(MessageRole::Assistant, "I recommend another choice."),
        ConversationMessage::new(MessageRole::User, "[auto] Background task stalled")
            .with_timestamp("2026-10-23T19:00:00Z"),
    ];

    assert!(extract_behavior_pairs(&messages).is_empty());
}

#[test]
fn tool_results_and_non_user_display_roles_break_pairing() {
    let messages = [
        ConversationMessage::new(MessageRole::Assistant, "I recommend a choice."),
        ConversationMessage::new(MessageRole::Assistant, "tool output").with_tool_result(),
        ConversationMessage::new(MessageRole::User, "A synthetic response.")
            .with_timestamp("2026-10-23T19:00:00Z"),
        ConversationMessage::new(MessageRole::Assistant, "I recommend another choice."),
        ConversationMessage::new(MessageRole::Assistant, "system text").with_display_role("system"),
        ConversationMessage::new(MessageRole::User, "Another synthetic response.")
            .with_timestamp("2026-10-23T19:00:00Z"),
    ];

    assert!(extract_behavior_pairs(&messages).is_empty());
}
