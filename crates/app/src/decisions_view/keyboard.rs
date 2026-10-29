//! Keyboard routing for the native inbox.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InboxKeyAction {
    CloseDetail,
    MoveSelection(isize),
    Snooze,
    Dictate,
    AcceptSelected,
    AnswerSelected,
    RejectSelected,
    Retry,
    Unhandled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InboxTabTarget {
    Row,
    Choices,
    Dictate,
    VoiceStop,
    Editor,
    SnoozeUndo,
    Unhandled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InboxFocusStop {
    Row,
    Choices,
    Dictate,
    VoiceStop,
    Editor,
    SnoozeUndo,
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct InboxTabStops {
    pub(super) before_editor: Vec<InboxFocusStop>,
    pub(super) after_editor: Vec<InboxFocusStop>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InboxKeyRoute {
    AnswerManual,
    AnswerChoice,
    Action(InboxKeyAction),
    LocalChoice,
    Fallback,
    PassThrough,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InboxKeyInputState {
    Plain,
    Modified,
    Held,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum InboxChoiceKey {
    #[default]
    None,
    Digit,
    Local,
    RowNext,
    RowPrevious,
}

pub(super) fn voice_capture_blocks_key(
    key: &str,
    named_action: Option<InboxKeyAction>,
    voice_active: bool,
) -> bool {
    voice_active
        && (key.eq_ignore_ascii_case("escape")
            || named_action == Some(InboxKeyAction::AnswerSelected))
}

#[derive(Clone, Copy, Debug)]
pub(super) struct InboxKeyRoutingContext {
    pub(super) named_action: Option<InboxKeyAction>,
    pub(super) focus: InboxFocusStop,
    pub(super) input_state: InboxKeyInputState,
    pub(super) detail_open: bool,
    pub(super) answer_action: InboxActionAvailability,
    pub(super) proposal_action: InboxActionAvailability,
    pub(super) retry_action: InboxActionAvailability,
    pub(super) choice_key: InboxChoiceKey,
}

pub(super) fn inbox_key_route(context: InboxKeyRoutingContext) -> InboxKeyRoute {
    let InboxKeyRoutingContext {
        named_action,
        focus,
        input_state,
        detail_open,
        answer_action,
        proposal_action,
        retry_action,
        choice_key,
    } = context;
    if focus == InboxFocusStop::Editor {
        if named_action == Some(InboxKeyAction::Dictate) {
            return InboxKeyRoute::Action(InboxKeyAction::Dictate);
        }
        if named_action == Some(InboxKeyAction::AnswerSelected) {
            return InboxKeyRoute::AnswerManual;
        }
        return InboxKeyRoute::PassThrough;
    }
    if input_state == InboxKeyInputState::Held
        && matches!(
            named_action,
            Some(InboxKeyAction::RejectSelected | InboxKeyAction::Retry)
        )
    {
        return InboxKeyRoute::PassThrough;
    }
    if input_state == InboxKeyInputState::Plain
        && detail_open
        && focus == InboxFocusStop::Row
        && matches!(
            choice_key,
            InboxChoiceKey::RowNext | InboxChoiceKey::RowPrevious
        )
    {
        return InboxKeyRoute::Action(InboxKeyAction::MoveSelection(
            if choice_key == InboxChoiceKey::RowNext {
                1
            } else {
                -1
            },
        ));
    }
    if input_state == InboxKeyInputState::Plain
        && detail_open
        && ((focus == InboxFocusStop::Choices && choice_key != InboxChoiceKey::None)
            || (focus == InboxFocusStop::Row && choice_key == InboxChoiceKey::Digit))
    {
        return InboxKeyRoute::LocalChoice;
    }
    if named_action == Some(InboxKeyAction::AnswerSelected) {
        return InboxKeyRoute::AnswerChoice;
    }
    if named_action == Some(InboxKeyAction::Snooze) {
        return InboxKeyRoute::Action(InboxKeyAction::Snooze);
    }
    if let Some(action @ InboxKeyAction::MoveSelection(_)) = named_action
        && focus != InboxFocusStop::Choices
    {
        return InboxKeyRoute::Action(action);
    }
    match named_action {
        Some(InboxKeyAction::AcceptSelected) => {
            return if answer_action == InboxActionAvailability::Available {
                InboxKeyRoute::Action(InboxKeyAction::AcceptSelected)
            } else {
                InboxKeyRoute::PassThrough
            };
        }
        Some(InboxKeyAction::RejectSelected) => {
            return if proposal_action == InboxActionAvailability::Available {
                InboxKeyRoute::Action(InboxKeyAction::RejectSelected)
            } else {
                InboxKeyRoute::PassThrough
            };
        }
        Some(InboxKeyAction::Retry) => {
            return if retry_action == InboxActionAvailability::Available {
                InboxKeyRoute::Action(InboxKeyAction::Retry)
            } else {
                InboxKeyRoute::PassThrough
            };
        }
        _ => {}
    }
    if input_state != InboxKeyInputState::Plain {
        return InboxKeyRoute::PassThrough;
    }
    named_action.map_or(InboxKeyRoute::Fallback, InboxKeyRoute::Action)
}

pub(super) fn inbox_tab_target(
    reverse: bool,
    current: InboxFocusStop,
    stops: &InboxTabStops,
) -> InboxTabTarget {
    let mut order = vec![InboxFocusStop::Row];
    order.extend(stops.before_editor.iter().copied());
    order.push(InboxFocusStop::Editor);
    order.extend(stops.after_editor.iter().copied());

    let Some(index) = order.iter().position(|stop| *stop == current) else {
        return InboxTabTarget::Unhandled;
    };
    if reverse && current == InboxFocusStop::Row {
        return stops
            .after_editor
            .last()
            .or_else(|| stops.before_editor.first())
            .copied()
            .map_or(InboxTabTarget::Unhandled, |stop| match stop {
                InboxFocusStop::Row => InboxTabTarget::Row,
                InboxFocusStop::Choices => InboxTabTarget::Choices,
                InboxFocusStop::Dictate => InboxTabTarget::Dictate,
                InboxFocusStop::VoiceStop => InboxTabTarget::VoiceStop,
                InboxFocusStop::Editor => InboxTabTarget::Editor,
                InboxFocusStop::SnoozeUndo => InboxTabTarget::SnoozeUndo,
                InboxFocusStop::Other => InboxTabTarget::Unhandled,
            });
    }
    let target = if reverse {
        index.checked_sub(1).map(|index| order[index])
    } else {
        order.get(index + 1).copied().or(Some(InboxFocusStop::Row))
    };
    match target {
        Some(InboxFocusStop::Row) => InboxTabTarget::Row,
        Some(InboxFocusStop::Choices) => InboxTabTarget::Choices,
        Some(InboxFocusStop::Dictate) => InboxTabTarget::Dictate,
        Some(InboxFocusStop::VoiceStop) => InboxTabTarget::VoiceStop,
        Some(InboxFocusStop::Editor) => InboxTabTarget::Editor,
        Some(InboxFocusStop::SnoozeUndo) => InboxTabTarget::SnoozeUndo,
        Some(InboxFocusStop::Other) | None => InboxTabTarget::Unhandled,
    }
}

pub(super) fn editor_tab_bindings() -> [gpui::KeyBinding; 2] {
    [
        gpui::KeyBinding::new("tab", gpui::NoAction, Some("Inbox > Input")),
        gpui::KeyBinding::new("shift-tab", gpui::NoAction, Some("Inbox > Input")),
    ]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum InboxActionAvailability {
    #[default]
    Unavailable,
    Available,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct InboxKeyContext {
    pub(super) detail_open: bool,
    pub(super) can_snooze: bool,
    pub(super) proposal_action: InboxActionAvailability,
}

pub(super) fn inbox_key_action(key: &str, context: InboxKeyContext) -> InboxKeyAction {
    match key.to_ascii_lowercase().as_str() {
        "escape" if context.detail_open => InboxKeyAction::CloseDetail,
        "j" | "down" => InboxKeyAction::MoveSelection(1),
        "k" | "up" => InboxKeyAction::MoveSelection(-1),
        "h" if context.can_snooze => InboxKeyAction::Snooze,
        "enter" if context.proposal_action == InboxActionAvailability::Available => {
            InboxKeyAction::AcceptSelected
        }
        _ => InboxKeyAction::Unhandled,
    }
}

pub(super) fn inbox_choice_key(
    focus: InboxFocusStop,
    key: &str,
    has_answer_choices: bool,
) -> InboxChoiceKey {
    match (focus, key) {
        (_, "1" | "2") if has_answer_choices => InboxChoiceKey::Digit,
        (InboxFocusStop::Choices, "j" | "k" | "up" | "down" | "enter") if has_answer_choices => {
            InboxChoiceKey::Local
        }
        (InboxFocusStop::Row, "j" | "down") => InboxChoiceKey::RowNext,
        (InboxFocusStop::Row, "k" | "up") => InboxChoiceKey::RowPrevious,
        _ => InboxChoiceKey::None,
    }
}

pub(super) fn named_inbox_key_action(
    event: &gpui::KeyDownEvent,
    keymap: Option<&crate::keymap::KeymapState>,
) -> Option<InboxKeyAction> {
    let keymap = keymap?;
    [
        (crate::keymap::ActionId::Dictate, InboxKeyAction::Dictate),
        (
            crate::keymap::ActionId::AcceptInbox,
            InboxKeyAction::AcceptSelected,
        ),
        (
            crate::keymap::ActionId::AnswerInbox,
            InboxKeyAction::AnswerSelected,
        ),
        (
            crate::keymap::ActionId::NextInbox,
            InboxKeyAction::MoveSelection(1),
        ),
        (
            crate::keymap::ActionId::PreviousInbox,
            InboxKeyAction::MoveSelection(-1),
        ),
        (crate::keymap::ActionId::SnoozeInbox, InboxKeyAction::Snooze),
        (
            crate::keymap::ActionId::RejectInbox,
            InboxKeyAction::RejectSelected,
        ),
        (crate::keymap::ActionId::RetryInbox, InboxKeyAction::Retry),
    ]
    .into_iter()
    .find_map(|(id, action)| crate::keymap::matches_state(event, id, keymap).then_some(action))
}

pub(super) fn proposal_action_is_available(
    can_answer: bool,
    transition_pending: bool,
    transition_in_flight: bool,
) -> bool {
    can_answer && !transition_pending && !transition_in_flight
}
