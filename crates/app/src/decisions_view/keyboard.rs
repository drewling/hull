//! Keyboard routing for the native inbox.

use super::{DecisionsView, detail, voice};
use crate::theme::INBOX_DETAIL_BREAKPOINT;
use gpui::{Context, Focusable, Window, px};
use std::time::Instant;

impl DecisionsView {
    pub(super) fn handle_inbox_key_at_focus(
        &mut self,
        event: &gpui::KeyDownEvent,
        forced_focus: Option<InboxFocusStop>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.handle_confirmation_key(event, window, cx) {
            return true;
        }
        let keymap = cx.try_global::<crate::keymap::KeymapState>();
        let named_action = named_inbox_key_action(event, keymap);
        let key = event.keystroke.key.to_ascii_lowercase();
        if self.handle_inbox_voice_key(event, &key, named_action, window, cx) {
            return true;
        }
        let focus = self.inbox_focus_at(forced_focus, window, cx);
        if self.handle_inbox_tab_key(event, focus, window, cx) {
            return true;
        }
        // Native controls own plain activation keys. Keep Inbox commands on its
        // root, rows, choices and editor, without stealing a focused button click.
        let plain_activation = matches!(key.as_str(), "enter" | "return" | "space")
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.shift;
        if focus == InboxFocusStop::Other
            && !self.focus_handle.is_focused(window)
            && window.focused(cx).is_some()
            && plain_activation
        {
            return false;
        }
        if plain_activation && self.handle_voice_button_activation(focus, window, cx) {
            return true;
        }
        if focus == InboxFocusStop::SnoozeUndo
            && plain_activation
            && let Some(id) = self
                .snoozed_toast
                .filter(|id| self.notices.toast.is_some() && self.state.snoozed.contains(id))
        {
            if !event.is_held {
                self.undo_snooze(id, window, cx);
            }
            window.prevent_default();
            return true;
        }
        let route = self.inbox_key_route_at_focus(named_action, focus, event, &key);
        match route {
            InboxKeyRoute::AnswerManual => {
                self.answer_manual_draft(cx);
                window.prevent_default();
                true
            }
            InboxKeyRoute::AnswerChoice => {
                self.answer_selected_choice(cx);
                window.prevent_default();
                true
            }
            InboxKeyRoute::Action(action) => self.dispatch_inbox_action(action, window, cx),
            InboxKeyRoute::LocalChoice => detail::handle_choice_key(self, event, window, cx),
            InboxKeyRoute::PassThrough => false,
            InboxKeyRoute::Fallback => {
                let context = InboxKeyContext {
                    detail_open: self.detail_open,
                    can_snooze: self.state.can_answer(),
                    proposal_action: if self.current_proposal_is_actionable() {
                        InboxActionAvailability::Available
                    } else {
                        InboxActionAvailability::Unavailable
                    },
                };
                let action = if matches!(key.as_str(), "j" | "k" | "h" | "enter") {
                    InboxKeyAction::Unhandled
                } else {
                    inbox_key_action(&key, context)
                };
                self.dispatch_inbox_action(action, window, cx)
            }
        }
    }

    fn handle_inbox_voice_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        key: &str,
        named_action: Option<InboxKeyAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.handle_dictate_key_down(event, window, cx) {
            return true;
        }
        let voice_active = matches!(
            self.inbox_voice.state,
            voice::VoiceState::Starting
                | voice::VoiceState::CancellingStart
                | voice::VoiceState::Recording { .. }
                | voice::VoiceState::Transcribing { .. }
        );
        if !event.is_held && key == "escape" && (self.inbox_voice.dictate_pending || voice_active) {
            if voice_active {
                self.notices
                    .confirm_action("Dictation discarded", Instant::now());
                self.cancel_answer_recording(cx);
            } else {
                self.inbox_voice.dictate_pending = false;
                self.inbox_voice.dictate_generation =
                    self.inbox_voice.dictate_generation.wrapping_add(1);
            }
            window.prevent_default();
            cx.stop_propagation();
            return true;
        }
        let blocked = voice_capture_blocks_key(key, named_action, voice_active);
        if blocked {
            window.prevent_default();
            cx.stop_propagation();
        }
        blocked
    }

    fn inbox_focus_at(
        &self,
        forced_focus: Option<InboxFocusStop>,
        window: &Window,
        cx: &Context<Self>,
    ) -> InboxFocusStop {
        forced_focus.unwrap_or_else(|| {
            if self.voice_stop_focus_handle.is_focused(window) {
                InboxFocusStop::VoiceStop
            } else if self.voice_focus_handle.is_focused(window) {
                InboxFocusStop::Dictate
            } else if self.choice_focus_handle.is_focused(window) {
                InboxFocusStop::Choices
            } else if self.row_focus_handle.is_focused(window) {
                InboxFocusStop::Row
            } else if self.snooze_undo_focus_handle.is_focused(window) {
                InboxFocusStop::SnoozeUndo
            } else if self.editor.read(cx).focus_handle(cx).is_focused(window) {
                InboxFocusStop::Editor
            } else {
                InboxFocusStop::Other
            }
        })
    }

    fn handle_voice_button_activation(
        &mut self,
        focus: InboxFocusStop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match focus {
            InboxFocusStop::Dictate => {
                self.dispatch_inbox_action(InboxKeyAction::Dictate, window, cx)
            }
            InboxFocusStop::VoiceStop => {
                self.stop_answer_recording(cx);
                window.prevent_default();
                true
            }
            _ => false,
        }
    }

    pub(super) fn inbox_detail_is_visible(&self, window: &Window) -> bool {
        self.detail_open || window.bounds().size.width >= px(INBOX_DETAIL_BREAKPOINT)
    }

    pub(super) fn inbox_voice_can_toggle(&self, window: &Window) -> bool {
        self.inbox_detail_is_visible(window)
            && self.state.can_answer()
            && self.editor_decision == self.state.selected
    }

    fn inbox_voice_action_is_visible(&self, window: &Window) -> bool {
        match self.inbox_voice.state {
            voice::VoiceState::Idle | voice::VoiceState::Draft | voice::VoiceState::Failed => {
                self.inbox_voice_can_toggle(window)
            }
            voice::VoiceState::Starting
            | voice::VoiceState::Recording { .. }
            | voice::VoiceState::Transcribing { .. } => true,
            voice::VoiceState::CancellingStart => false,
        }
    }

    // Tab follows the visible detail, not the narrow-layout navigation flag.
    pub(super) fn handle_inbox_tab_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        current: InboxFocusStop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let detail_visible =
            self.detail_open || window.bounds().size.width >= px(INBOX_DETAIL_BREAKPOINT);
        if !detail_visible || event.is_held || !event.keystroke.key.eq_ignore_ascii_case("tab") {
            return false;
        }
        let choice_focused = self.choice_focus_handle.is_focused(window);
        let dictate_focused = self.voice_focus_handle.is_focused(window);
        let voice_stop_focused = self.voice_stop_focus_handle.is_focused(window);
        let row_focused = self.row_focus_handle.is_focused(window);
        let snooze_undo_focused = self.snooze_undo_focus_handle.is_focused(window);
        let has_choices = self.state.selected().is_some_and(|snapshot| {
            !detail::answer_choices(&snapshot.request, &self.state.draft).is_empty()
        });
        let current = if current != InboxFocusStop::Editor && voice_stop_focused {
            InboxFocusStop::VoiceStop
        } else if current != InboxFocusStop::Editor && dictate_focused {
            InboxFocusStop::Dictate
        } else if current != InboxFocusStop::Editor && choice_focused {
            InboxFocusStop::Choices
        } else if current != InboxFocusStop::Editor && row_focused {
            InboxFocusStop::Row
        } else if current != InboxFocusStop::Editor && snooze_undo_focused {
            InboxFocusStop::SnoozeUndo
        } else if current != InboxFocusStop::Editor {
            InboxFocusStop::Other
        } else {
            current
        };
        let has_snooze_undo = self.snoozed_toast.is_some() && self.notices.toast.is_some();
        let has_dictate = self.inbox_voice_action_is_visible(window);
        let has_voice_stop = matches!(self.inbox_voice.state, voice::VoiceState::Recording { .. });
        let target = inbox_tab_target(
            event.keystroke.modifiers.shift,
            current,
            &InboxTabStops {
                before_editor: [
                    has_choices.then_some(InboxFocusStop::Choices),
                    has_dictate.then_some(InboxFocusStop::Dictate),
                    has_voice_stop.then_some(InboxFocusStop::VoiceStop),
                ]
                .into_iter()
                .flatten()
                .collect(),
                after_editor: has_snooze_undo
                    .then_some(InboxFocusStop::SnoozeUndo)
                    .into_iter()
                    .collect(),
            },
        );
        if (current == InboxFocusStop::SnoozeUndo || target == InboxTabTarget::SnoozeUndo)
            && let Some(toast) = &mut self.notices.toast
        {
            toast.set_focused(target == InboxTabTarget::SnoozeUndo, Instant::now());
        }
        match target {
            InboxTabTarget::Row => self.row_focus_handle.focus(window, cx),
            InboxTabTarget::Choices => self.choice_focus_handle.focus(window, cx),
            InboxTabTarget::Dictate => self.voice_focus_handle.focus(window, cx),
            InboxTabTarget::VoiceStop => self.voice_stop_focus_handle.focus(window, cx),
            InboxTabTarget::Editor => self.editor.read(cx).focus_handle(cx).focus(window, cx),
            InboxTabTarget::SnoozeUndo => self.snooze_undo_focus_handle.focus(window, cx),
            InboxTabTarget::Unhandled => return false,
        }
        window.prevent_default();
        cx.notify();
        true
    }
}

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

pub(super) fn voice_capture_blocks_key(
    key: &str,
    named_action: Option<InboxKeyAction>,
    voice_active: bool,
) -> bool {
    voice_active
        && (key.eq_ignore_ascii_case("escape")
            || named_action == Some(InboxKeyAction::AnswerSelected))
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
    let target = if reverse && current == InboxFocusStop::Row {
        order.last().copied()
    } else if reverse {
        index.checked_sub(1).map(|index| order[index])
    } else {
        order.get(index + 1).copied()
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
        (crate::keymap::ActionId::Dictate, InboxKeyAction::Dictate),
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
