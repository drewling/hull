use super::*;

#[test]
fn inbox_key_routes_respect_row_choice_and_editor_focus() {
    let row_j = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::MoveSelection(1)),
        focus: InboxFocusStop::Row,
        detail_open: true,
        ..routing_context()
    });
    assert_eq!(
        row_j,
        InboxKeyRoute::Action(InboxKeyAction::MoveSelection(1))
    );

    let choice_j = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::MoveSelection(1)),
        focus: InboxFocusStop::Choices,
        detail_open: true,
        choice_key: InboxChoiceKey::Local,
        ..routing_context()
    });
    assert_eq!(choice_j, InboxKeyRoute::LocalChoice);
    assert_eq!(
        inbox_choice_key(InboxFocusStop::Choices, "space", true),
        InboxChoiceKey::Local,
        "Space should activate the focused radio choice, not submit the answer"
    );

    let editor_digit = inbox_key_route(InboxKeyRoutingContext {
        focus: InboxFocusStop::Editor,
        detail_open: true,
        choice_key: InboxChoiceKey::Digit,
        ..routing_context()
    });
    assert_eq!(editor_digit, InboxKeyRoute::PassThrough);

    let editor_submit = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::AnswerSelected),
        focus: InboxFocusStop::Editor,
        detail_open: true,
        input_state: InboxKeyInputState::Modified,
        ..routing_context()
    });
    assert_eq!(editor_submit, InboxKeyRoute::AnswerManual);

    let choice_submit = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::AnswerSelected),
        focus: InboxFocusStop::Choices,
        detail_open: true,
        input_state: InboxKeyInputState::Modified,
        ..routing_context()
    });
    assert_eq!(choice_submit, InboxKeyRoute::AnswerChoice);

    let accept = inbox_key_route(InboxKeyRoutingContext {
        named_action: Some(InboxKeyAction::AcceptSelected),
        answer_action: InboxActionAvailability::Available,
        ..routing_context()
    });
    assert_eq!(
        accept,
        InboxKeyRoute::Action(InboxKeyAction::AcceptSelected)
    );
}

#[test]
fn active_inbox_voice_capture_blocks_answer_and_escape_but_not_dictate() {
    assert!(voice_capture_blocks_key(
        "enter",
        Some(InboxKeyAction::AnswerSelected),
        true
    ));
    assert!(voice_capture_blocks_key("escape", None, true));
    assert!(!voice_capture_blocks_key(
        "cmd-shift-d",
        Some(InboxKeyAction::Dictate),
        true
    ));
    assert!(!voice_capture_blocks_key(
        "enter",
        Some(InboxKeyAction::AnswerSelected),
        false
    ));
}

fn routing_context() -> InboxKeyRoutingContext {
    InboxKeyRoutingContext {
        named_action: None,
        focus: InboxFocusStop::Other,
        input_state: InboxKeyInputState::Plain,
        detail_open: false,
        answer_action: InboxActionAvailability::Unavailable,
        retry_action: InboxActionAvailability::Unavailable,
        choice_key: InboxChoiceKey::None,
    }
}

#[test]
fn named_retry_binding_dispatches_defaults_and_custom_chords() {
    let directory = tempfile::tempdir().expect("temporary keymap directory");
    let mut keymap = crate::keymap::KeymapState::with_path(directory.path().join("keymap.json"));
    assert_eq!(
        crate::keymap::display_state_chord(crate::keymap::ActionId::RetryInbox, &keymap).as_deref(),
        Some("R")
    );

    {
        let (chord, expected) = ("r", InboxKeyAction::Retry);
        let event = gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse(chord).expect("default shortcut parses"),
            is_held: false,
            prefer_character_input: false,
        };
        assert_eq!(
            named_inbox_key_action(&event, Some(&keymap)),
            Some(expected)
        );
    }

    keymap
        .set(crate::keymap::ActionId::RetryInbox, Some("t".to_owned()))
        .expect("customize Retry");
    assert_eq!(
        crate::keymap::display_state_chord(crate::keymap::ActionId::RetryInbox, &keymap).as_deref(),
        Some("T")
    );

    {
        let (chord, expected) = ("t", InboxKeyAction::Retry);
        let event = gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse(chord).expect("custom shortcut parses"),
            is_held: false,
            prefer_character_input: false,
        };
        assert_eq!(
            named_inbox_key_action(&event, Some(&keymap)),
            Some(expected)
        );
    }
    {
        let chord = "r";
        let event = gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse(chord).expect("default shortcut parses"),
            is_held: false,
            prefer_character_input: false,
        };
        assert_eq!(named_inbox_key_action(&event, Some(&keymap)), None);
    }
}

#[test]
fn arrow_fallback_moves_selection_without_repurposing_escape() {
    assert_eq!(inbox_key_action("down"), InboxKeyAction::MoveSelection(1));
    assert_eq!(inbox_key_action("up"), InboxKeyAction::MoveSelection(-1));
    assert_eq!(inbox_key_action("escape"), InboxKeyAction::Unhandled);
}

#[test]
fn confirmation_keys_cancel_and_confirm_once_but_ignore_held_enter() {
    assert_eq!(
        confirmation_key_action("escape", false, false, ConfirmationButtonFocus::None),
        ConfirmationKeyAction::Cancel
    );
    assert_eq!(
        confirmation_key_action("enter", false, false, ConfirmationButtonFocus::Approve),
        ConfirmationKeyAction::Confirm
    );
    assert_eq!(
        confirmation_key_action("enter", false, false, ConfirmationButtonFocus::Cancel),
        ConfirmationKeyAction::Cancel
    );
    assert_eq!(
        confirmation_key_action("space", false, false, ConfirmationButtonFocus::Cancel),
        ConfirmationKeyAction::Cancel
    );
    assert_eq!(
        confirmation_key_action("space", false, false, ConfirmationButtonFocus::Approve),
        ConfirmationKeyAction::Confirm
    );
    assert_eq!(
        confirmation_key_action("enter", true, false, ConfirmationButtonFocus::Approve),
        ConfirmationKeyAction::Swallow
    );
    assert_eq!(
        confirmation_key_action("j", false, false, ConfirmationButtonFocus::None),
        ConfirmationKeyAction::Swallow
    );
    assert_eq!(
        confirmation_key_action("tab", false, false, ConfirmationButtonFocus::None),
        ConfirmationKeyAction::FocusNext
    );
    assert_eq!(
        confirmation_key_action("tab", false, true, ConfirmationButtonFocus::None),
        ConfirmationKeyAction::FocusPrevious
    );
}

#[test]
fn resolve_block_requires_nonempty_editor_text_before_it_can_be_submitted() {
    let (mut snapshot, _) = crate::decisions::test_support::fixture();
    let resolve_option = &mut snapshot.request.response_options[0];
    resolve_option.response = DecisionResponseKind::ResolveBlock;
    resolve_option.constraints.clear();
    assert_eq!(detail::answer_choices(&snapshot.request, ""), Vec::new());
    assert_eq!(
        detail::answer_choices(&snapshot.request, "  \n"),
        Vec::new()
    );
    assert_eq!(
        manual_answer_payload(&snapshot.request, "The issue is resolved")
            .map(|(_, payload)| payload),
        Some(DecisionResponsePayload::ResolveBlock {
            answer: "The issue is resolved".into()
        })
    );

    let option = hull_core::DecisionOption {
        id: DecisionOptionId::new(),
        response: DecisionResponseKind::ResolveBlock,
        label: "Resolve with an explanation".into(),
        constraints: vec![],
    };

    assert_eq!(option_payloads(&option, ""), Vec::new());
    assert_eq!(option_payloads(&option, "  \n"), Vec::new());
    assert_eq!(
        option_payloads(&option, "The issue is resolved"),
        vec![DecisionResponsePayload::ResolveBlock {
            answer: "The issue is resolved".into()
        }]
    );

    let constrained = hull_core::DecisionOption {
        constraints: vec![DecisionConstraint::NonEmptyText],
        ..option
    };
    assert_eq!(option_payloads(&constrained, ""), Vec::new());
    assert_eq!(
        option_payloads(&constrained, "safe"),
        vec![DecisionResponsePayload::ResolveBlock {
            answer: "safe".into()
        }]
    );
}
