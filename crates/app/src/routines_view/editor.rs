use super::*;
use crate::dialogs::WindowDialogExt as _;

type SaveFailureContext = (
    Option<Rc<()>>,
    Option<PendingCommand>,
    Option<CommandId>,
    Option<Rc<()>>,
);

pub(super) fn show_save_error(
    view: gpui::WeakEntity<RoutinesView>,
    selection: ProjectSelection,
    (failure, command, author, stale): SaveFailureContext,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    use crate::toast_stack::ToastWindowExt as _;
    let local = view
        .update(cx, |view, cx| {
            stale.as_ref().is_some_and(|stale| {
                view.selection == selection
                    && view.editor_open
                    && view
                        .editor_dialog
                        .as_ref()
                        .is_some_and(|(owner, _)| owner.is_some())
                    && view
                        .stale_save_failure
                        .as_ref()
                        .is_some_and(|live| Rc::ptr_eq(live, stale))
            }) || failure.as_ref().is_some_and(|failure| {
                view.selection == selection
                    && view.editor_open
                    && view
                        .editor_dialog
                        .as_ref()
                        .is_some_and(|(owner, _)| owner.is_some())
                    && !view.mutation_busy
                    && view
                        .save_failure
                        .as_ref()
                        .is_some_and(|current| Rc::ptr_eq(current, failure))
                    && view.pending_command == command
                    && view.pending_author.as_ref().map(|author| author.request) == author
                    && view.editor_retry_matches(cx)
            })
        })
        .unwrap_or(false);
    if local {
        window.remove_toast::<RoutinesView>(cx);
        return;
    }
    let notification = crate::toast_stack::Notice::error()
        .id::<RoutinesView>()
        .message("Couldn’t save routine.");
    let notification = if let Some(failure) = failure {
        notification.action(move |_, cx| {
            let view = view.clone();
            let notification = cx.weak_entity();
            let command = command.clone();
            let failure = failure.clone();
            crate::theme::toast_retry("retry-routine-save").on_click(move |_, window, cx| {
                let admitted = view
                    .update(cx, |view, cx| {
                        view.retry_save(selection, (&failure, &command, author), cx)
                    })
                    .unwrap_or(false);
                if admitted {
                    notification
                        .update(cx, |notice, cx| notice.dismiss(window, cx))
                        .ok();
                }
            })
        })
    } else {
        notification
    };
    window.push_toast(notification, cx);
}

impl RoutinesView {
    fn owns_editor_dialog(&self, intent: &Rc<()>, owner: &FocusHandle) -> bool {
        self.editor_dialog
            .as_ref()
            .is_some_and(|(current_owner, current)| {
                current_owner.as_ref() == Some(owner) && Rc::ptr_eq(current, intent)
            })
    }

    fn editor_failure_notice(
        &self,
        (intent, owner, failure, retryable): (&Rc<()>, &FocusHandle, &Rc<()>, bool),
        cx: &mut Context<Self>,
    ) -> Entity<crate::toast_stack::Notice> {
        let selection = self.selection;
        let command = self.pending_command.clone();
        let author = self.pending_author.as_ref().map(|author| author.request);
        let retry_view = cx.weak_entity();
        let dismiss_view = retry_view.clone();
        let retry_intent = intent.clone();
        let dismiss_intent = intent.clone();
        let retry_owner = owner.clone();
        let dismiss_owner = owner.clone();
        let retry_failure = failure.clone();
        let dismiss_failure = failure.clone();
        cx.new(|_| {
            let notice = crate::toast_stack::Notice::error()
                .message(if retryable {
                    "Couldn’t save routine."
                } else {
                    "Couldn’t save the previous draft."
                })
                .standalone()
                .with_dismiss("dismiss-routine-save")
                .on_dismiss(move |window, cx| {
                    drop(dismiss_view.update(cx, |view, cx| {
                        if !view.owns_editor_dialog(&dismiss_intent, &dismiss_owner) {
                            return;
                        }
                        let failure = if retryable {
                            &mut view.save_failure
                        } else {
                            &mut view.stale_save_failure
                        };
                        if failure
                            .as_ref()
                            .is_some_and(|live| Rc::ptr_eq(live, &dismiss_failure))
                        {
                            *failure = None;
                            view.outcome_input
                                .read(cx)
                                .focus_handle(cx)
                                .focus(window, cx);
                            cx.notify();
                        }
                    }));
                });
            if !retryable {
                return notice;
            }
            notice.action(move |_, _| {
                let view = retry_view.clone();
                let intent = retry_intent.clone();
                let owner = retry_owner.clone();
                let failure = retry_failure.clone();
                let command = command.clone();
                crate::theme::toast_retry("retry-routine-save").on_click(move |_, window, cx| {
                    drop(view.update(cx, |view, cx| {
                        if view.owns_editor_dialog(&intent, &owner)
                            && view.retry_save(selection, (&failure, &command, author), cx)
                        {
                            owner.focus(window, cx);
                        }
                    }));
                })
            })
        })
    }

    pub(super) fn open_editor(
        &mut self,
        routine: Option<&RoutineDefinition>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.instruction_load_task = None;
        self.instruction_failure = None;
        self.instruction_loaded = routine.is_none();
        self.instruction_editable = routine.is_none();
        self.editor_return = window.focused(cx).map(EditorReturnTarget::Focus);
        self.editing.clone_from(&routine.cloned());
        self.create_enabled = true;
        self.editor_error = None;
        self.save_failure = None;
        self.stale_save_failure = None;
        self.time_edited = false;
        self.time_error_visible = false;
        self.frequency = routine
            .map(|item| frequency_for_recurrence(&item.recurrence))
            .unwrap_or_default();
        self.frequency_change = FrequencyChange::Unchanged;
        let target = routine
            .as_ref()
            .map(|item| item.target)
            .or_else(|| self.seat_names.keys().copied().min());
        self.selected_target = target;
        let title = routine
            .as_ref()
            .map_or_else(String::new, |item| item.work.outcome.clone());
        let time = routine
            .as_ref()
            .map_or_else(String::new, |item| recurrence_time(&item.recurrence));
        self.outcome_input
            .update(cx, |input, cx| input.set_value(title, window, cx));
        self.time_input
            .update(cx, |input, cx| input.set_value(time, window, cx));
        let date = routine.map_or(Date::Single(None), |item| recurrence_date(&item.recurrence));
        self.date_picker.update(cx, |picker, cx| {
            picker.set_date(date, window, cx);
        });
        self.instruction_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.editor_open = true;
        if let Some(routine) = routine {
            self.load_instruction(routine.clone(), window, cx);
        }
        self.edit_base_state = EditBaseState::Current;
        self.focus_title_after_open = true;
        self.editor_error = if target.is_none() {
            Some("Add a seat to this project before creating a routine.")
        } else {
            None
        };
        self.open_editor_dialog(window, cx);
        cx.notify();
    }

    pub(super) fn open_editor_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((Some(owner), _)) = self.editor_dialog.take() {
            window.close_owned_dialog(&owner, cx);
        }
        self.mount_editor_dialog(Rc::new(()), window, cx);
    }

    pub(crate) fn set_editor_visible(
        &mut self,
        visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if visible {
            if let Some((None, intent)) = self.editor_dialog.as_ref() {
                self.mount_editor_dialog(intent.clone(), window, cx);
                self.focus_title_after_open = true;
                cx.notify();
            }
        } else if let Some((owner, _)) = self.editor_dialog.as_mut()
            && let Some(owner) = owner.take()
        {
            window.close_owned_dialog(&owner, cx);
        }
    }

    fn mount_editor_dialog(&mut self, intent: Rc<()>, window: &mut Window, cx: &mut Context<Self>) {
        let rendered_intent = intent.clone();
        let mounted_owner = Rc::new(std::cell::RefCell::new(None::<FocusHandle>));
        let owner_slot = mounted_owner.clone();
        let notice_slot = Rc::new(std::cell::RefCell::new(
            None::<(Rc<()>, Entity<crate::toast_stack::Notice>)>,
        ));
        let weak = cx.weak_entity();
        let owner = window.open_owned_dialog(cx, move |dialog, _, app| {
            let Some(rendered_owner) = owner_slot.borrow().clone() else {
                return dialog;
            };
            let Some(view) = weak.upgrade() else {
                return dialog;
            };
            view.update(app, |view, cx| {
                let title = if view.editing.is_some() {
                    "Edit routine"
                } else {
                    "New routine"
                };
                let content_view = weak.clone();
                let content_intent = rendered_intent.clone();
                let content_owner = rendered_owner.clone();
                let cancel_view = weak.clone();
                let cancel_intent = rendered_intent.clone();
                let cancel_owner = rendered_owner.clone();
                let save = view.editor_save_action(&rendered_intent, &rendered_owner, cx);
                let footer =
                    view.render_editor_footer(&rendered_intent, &rendered_owner, &save, cx);
                let failure = view
                    .save_failure
                    .clone()
                    .filter(|_| view.editor_retry_matches(cx))
                    .map(|failure| (failure, true))
                    .or_else(|| {
                        view.stale_save_failure
                            .clone()
                            .map(|failure| (failure, false))
                    })
                    .filter(|_| {
                        view.editor_open
                            && !view.mutation_busy
                            && view.owns_editor_dialog(&rendered_intent, &rendered_owner)
                    });
                let notice = failure.and_then(|(failure, retryable)| {
                    let mut slot = notice_slot.borrow_mut();
                    if !slot
                        .as_ref()
                        .is_some_and(|(live, _)| Rc::ptr_eq(live, &failure))
                    {
                        let notice = view.editor_failure_notice(
                            (&rendered_intent, &rendered_owner, &failure, retryable),
                            cx,
                        );
                        *slot = Some((failure, notice));
                    }
                    slot.as_ref().map(|(_, notice)| notice.clone())
                });
                if view.save_failure.is_none() && view.stale_save_failure.is_none() {
                    notice_slot.borrow_mut().take();
                }
                dialog
                    .title(title)
                    .width(px(ROUTINES_EDITOR_MAX_WIDTH))
                    .keyboard(true)
                    .overlay_closable(false)
                    .close_button(false)
                    .on_ok(save.confirm())
                    .on_cancel(move |_, window, app| {
                        drop(cancel_view.update(app, |view, cx| {
                            if !view.editor_dialog.as_ref().is_some_and(|(owner, intent)| {
                                owner.as_ref() == Some(&cancel_owner)
                                    && Rc::ptr_eq(intent, &cancel_intent)
                            }) {
                                return;
                            }
                            view.close_editor(window, cx);
                        }));
                        false
                    })
                    .content(move |content, _window, app| {
                        match content_view.update(app, |view, cx| {
                            // A closed editor keeps its content while the dialog leaves; only a
                            // newer editor dialog takes the content away.
                            if view.editor_dialog.as_ref().is_none_or(|(owner, current)| {
                                owner.as_ref() == Some(&content_owner)
                                    && Rc::ptr_eq(current, &content_intent)
                            }) {
                                view.render_editor_content(&content_intent, &content_owner, cx)
                            } else {
                                div().into_any_element()
                            }
                        }) {
                            Ok(body) => content.min_h_0().child(body),
                            Err(_) => content,
                        }
                    })
                    .footer(
                        gpui::div()
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .when_some(notice, |footer, notice| footer.child(notice))
                            .child(footer),
                    )
            })
        });
        *mounted_owner.borrow_mut() = Some(owner.clone());
        self.editor_focus = owner.clone();
        self.editor_dialog = Some((Some(owner), intent));
    }

    pub(super) fn load_instruction(
        &mut self,
        routine: RoutineDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editor_open
            || self.instruction_loaded
            || self.instruction_load_task.is_some()
            || self.editing.as_ref().map(|item| (item.id, item.revision))
                != Some((routine.id, routine.revision))
        {
            return;
        }
        self.instruction_failure = None;
        let data = self.data.clone();
        let selection = self.selection;
        let window_handle = window.window_handle();
        self.instruction_load_task = Some(cx.spawn(async move |view, cx| {
            let result = data.load_routine_instruction(routine.id).await;
            cx.update_window(window_handle, |_, window, cx| {
                view.update(cx, |this, cx| {
                    if this.selection != selection
                        || !this.editor_open
                        || this.editing.as_ref().map(|item| (item.id, item.revision))
                            != Some((routine.id, routine.revision))
                    {
                        return;
                    }
                    this.instruction_load_task = None;
                    if let Ok((revision, instruction)) = result
                        && revision == routine.revision
                    {
                        this.instruction_loaded = true;
                        this.instruction_editable = instruction.is_some();
                        this.instruction_input.update(cx, |input, cx| {
                            input.set_value(instruction.unwrap_or_default(), window, cx);
                        });
                    } else {
                        this.instruction_failure = Some(Rc::new(()));
                    }
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn discard_failed_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mutation_busy {
            return;
        }
        self.save_failure = None;
        let pending_save = self.pending_command.as_ref().is_some_and(|command| {
            matches!(command, PendingCommand::Create(_) | PendingCommand::Edit(_))
        });
        if pending_save || self.pending_author.is_some() {
            use crate::toast_stack::ToastWindowExt as _;
            self.pending_command = None;
            self.pending_author = None;
            window.remove_toast::<Self>(cx);
        }
    }

    pub(super) fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.instruction_load_task = None;
        self.instruction_failure = None;
        self.discard_failed_save(window, cx);
        self.stale_save_failure = None;
        if let Some(draft) = self.conflict_draft.as_mut()
            && self
                .editing
                .as_ref()
                .is_some_and(|editing| editing.id == draft.editing.id)
        {
            draft.editing = self
                .editing
                .clone()
                .unwrap_or_else(|| draft.editing.clone());
            draft.selected_target = self.selected_target;
            draft.frequency = self.frequency;
            draft.frequency_change = self.frequency_change;
            draft.title = self.outcome_input.read(cx).value().to_string();
            draft.time = self.time_input.read(cx).value().to_string();
            draft.date = self.date_picker.read(cx).date();
            draft.instruction = self.instruction_input.read(cx).value().to_string();
            draft.instruction_editable = self.instruction_editable;
        }
        self.editor_open = false;
        // The dialog shows the routine it edits while it leaves, so that clears after the exit.
        let clear_edit = |view: &mut Self, cx: &mut Context<Self>| {
            view.editing = None;
            view.edit_base_state = EditBaseState::Current;
            view.editor_error = None;
            cx.notify();
        };
        if let Some((Some(owner), _)) = self.editor_dialog.take() {
            let weak = cx.weak_entity();
            window.close_owned_dialog_then(&owner, cx, move |_, cx| {
                weak.update(cx, clear_edit).ok();
            });
        } else {
            clear_edit(self, cx);
        }
        if let Some(EditorReturnTarget::Focus(focus)) = self.editor_return.take()
            && self.editor_focus.contains_focused(window, cx)
        {
            let closing_focus = window.focused(cx);
            let selection = self.selection;
            cx.on_next_frame(window, move |this, window, cx| {
                if !this.editor_open
                    && this.selection == selection
                    && window.focused(cx) == closing_focus
                {
                    focus.focus(window, cx);
                }
            });
        }
        cx.notify();
    }

    pub(super) fn handle_editor_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editor_open {
            return;
        }
        let key = editor_key_action(
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.shift,
            event.keystroke.modifiers.control
                || event.keystroke.modifiers.alt
                || event.keystroke.modifiers.platform
                || event.keystroke.modifiers.function,
        );
        if key == EditorKeyAction::Close {
            // The date picker closes its own calendar on Escape and passes
            // Escape on to the dialog only when the calendar is already closed.
            if self
                .date_picker
                .focus_handle(cx)
                .contains_focused(window, cx)
            {
                return;
            }
            self.close_editor(window, cx);
            window.prevent_default();
            cx.stop_propagation();
        } else if matches!(key, EditorKeyAction::Next | EditorKeyAction::Previous) {
            self.move_editor_focus(key == EditorKeyAction::Previous, window, cx);
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    pub(super) fn move_editor_focus(
        &mut self,
        previous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let first_stop = self.outcome_input.read(cx).focus_handle(cx);
        crate::focus_trap::cycle_focus_within(
            &self.editor_focus,
            &first_stop,
            previous,
            window,
            cx,
        );
    }

    pub(super) fn select_frequency(
        &mut self,
        frequency: Frequency,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.frequency == frequency {
            return;
        }
        self.discard_failed_save(window, cx);
        self.frequency = frequency;
        self.frequency_change = FrequencyChange::UserSelected;
        cx.notify();
    }

    pub(super) fn build_editor_recurrence(
        &self,
        hour: i8,
        minute: i8,
        cx: &Context<Self>,
    ) -> Result<Recurrence, &'static str> {
        let original = self.editing.as_ref().map(|item| &item.recurrence);
        if self.frequency != Frequency::Once {
            return recurring_schedule(
                original,
                self.frequency,
                self.frequency_change,
                hour,
                minute,
            );
        }
        let date = self
            .date_picker
            .read(cx)
            .date()
            .start()
            .and_then(|date| date.to_string().parse::<jiff::civil::Date>().ok())
            .ok_or("Choose a date for this one-off routine.")?;
        one_off_schedule(
            original,
            date,
            jiff::civil::time(hour, minute, 0, 0),
            &jiff::tz::TimeZone::system(),
        )
    }

    pub(super) fn editor_recurrence(
        &mut self,
        hour: i8,
        minute: i8,
        cx: &mut Context<Self>,
    ) -> Option<Recurrence> {
        self.build_editor_recurrence(hour, minute, cx)
            .map_err(|message| {
                self.editor_error = Some(message);
                cx.notify();
            })
            .ok()
    }
}
