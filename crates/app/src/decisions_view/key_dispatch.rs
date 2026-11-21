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
                    self.answer_selected_choice(window, cx);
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
            self.accept_selected(window, cx);
        }
        window.prevent_default();
    }

    pub(super) fn focus_inbox_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inline {
            self.choice_focus_handle.focus(window, cx);
        }
        window.prevent_default();
    }

    pub(super) fn handle_confirmation_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(input) = self.confirmation.as_ref() else {
            return false;
        };
        let focus = if self.confirmation_cancel_focus.is_focused(window) {
            ConfirmationButtonFocus::Cancel
        } else if self.confirmation_confirm_focus.is_focused(window) {
            ConfirmationButtonFocus::Approve
        } else {
            ConfirmationButtonFocus::None
        };
        if matches!(event.keystroke.key.as_str(), "enter" | "space")
            && event.keystroke.modifiers != gpui::Modifiers::default()
        {
            window.prevent_default();
            return true;
        }
        let action = confirmation_key_action(
            &event.keystroke.key.to_ascii_lowercase(),
            event.is_held,
            event.keystroke.modifiers.shift,
            focus,
        );
        match action {
            ConfirmationKeyAction::Cancel => self.cancel_confirmation(window, cx),
            ConfirmationKeyAction::Confirm => self.begin_submission(input.clone(), cx),
            ConfirmationKeyAction::FocusNext | ConfirmationKeyAction::FocusPrevious => {
                crate::focus_trap::cycle_focus_within(
                    &self.confirmation_group_focus,
                    &self.confirmation_cancel_focus,
                    action == ConfirmationKeyAction::FocusPrevious,
                    window,
                    cx,
                );
            }
            ConfirmationKeyAction::Swallow => {}
        }
        window.prevent_default();
        true
    }
}
