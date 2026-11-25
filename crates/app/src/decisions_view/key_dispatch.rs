use super::*;

impl DecisionsView {
    pub(super) fn handle_inbox_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.handle_inbox_key_at_focus(event, None, window, cx)
    }

    pub(super) fn handle_inbox_editor_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.handle_inbox_key_at_focus(event, Some(InboxFocusStop::Editor), window, cx)
    }

    pub(super) fn inbox_key_route_at_focus(
        &self,
        named_action: Option<InboxKeyAction>,
        focus: InboxFocusStop,
        event: &gpui::KeyDownEvent,
        window: &Window,
    ) -> InboxKeyRoute {
        let input_state = if event.is_held {
            InboxKeyInputState::Held
        } else if event.keystroke.modifiers.platform
            || event.keystroke.modifiers.control
            || event.keystroke.modifiers.alt
            || event.keystroke.modifiers.shift
        {
            InboxKeyInputState::Modified
        } else {
            InboxKeyInputState::Plain
        };
        let answer_action = if self.state.can_answer() {
            InboxActionAvailability::Available
        } else {
            InboxActionAvailability::Unavailable
        };
        let retry_action = if self.can_retry_selected() {
            InboxActionAvailability::Available
        } else {
            InboxActionAvailability::Unavailable
        };
        let detail_open = self.inbox_detail_is_visible(window);
        let choice_key = if detail_open {
            let has_answer_choices = self.state.selected().is_some_and(|snapshot| {
                !detail::answer_choices(&snapshot.request, &self.state.draft).is_empty()
            });
            inbox_choice_key(
                focus,
                &event.keystroke.key.to_ascii_lowercase(),
                has_answer_choices,
            )
        } else {
            InboxChoiceKey::None
        };
        inbox_key_route(InboxKeyRoutingContext {
            named_action,
            focus,
            input_state,
            detail_open,
            answer_action,
            retry_action,
            choice_key,
        })
    }

    pub(super) fn dispatch_inbox_action(
        &mut self,
        action: InboxKeyAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.inline && matches!(action, InboxKeyAction::MoveSelection(_)) {
            return false;
        }
        match action {
            InboxKeyAction::Dictate => {
                if !self.inbox_voice_can_toggle(window) {
                    window.prevent_default();
                    return true;
                }
                self.dictation
                    .update(cx, |dictation, cx| dictation.toggle(cx));
                window.prevent_default();
                true
            }
            InboxKeyAction::MoveSelection(direction) => {
                match direction {
                    1 => window.dispatch_action(Box::new(MoveNextInboxItem), cx),
                    -1 => window.dispatch_action(Box::new(MovePreviousInboxItem), cx),
                    _ => return false,
                }
                window.prevent_default();
                true
            }
            InboxKeyAction::AcceptSelected => {
                window.dispatch_action(Box::new(ActivateInboxItem), cx);
                window.prevent_default();
                true
            }
            InboxKeyAction::AnswerSelected => {
                if self.detail_open {
                    self.answer_selected_choice(cx);
                }
                window.prevent_default();
                true
            }
            InboxKeyAction::Retry => {
                self.retry(cx);
                window.prevent_default();
                true
            }
            InboxKeyAction::Unhandled => false,
        }
    }

    pub(super) fn handle_inbox_selection_move(
        &mut self,
        direction: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.inline
            && let Some(id) = self.state.move_selection(direction)
        {
            self.reveal_selected_row.set(true);
            self.select(id, self.inbox_detail_is_visible(window), window, cx);
        }
        window.prevent_default();
    }

    pub(super) fn activate_inbox_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.row_focus_handle.is_focused(window) && !self.inbox_detail_is_visible(window) {
            if let Some(id) = self.state.selected {
                self.select(id, true, window, cx);
            }
        } else {
            self.accept_selected(cx);
        }
        window.prevent_default();
    }

    pub(super) fn focus_inbox_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inline {
            self.choice_focus_handle.focus(window, cx);
        }
        window.prevent_default();
    }
}
