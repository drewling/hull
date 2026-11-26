use super::*;

impl RoutinesView {
    pub(super) fn open_editor(
        &mut self,
        routine: Option<&RoutineDefinition>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.instruction_load_task = None;
        self.instruction_loaded = routine.is_none();
        self.instruction_editable = routine.is_none();
        self.editor_return = window.focused(cx).map(EditorReturnTarget::Focus);
        self.editing.clone_from(&routine.cloned());
        self.editor_error = None;
        self.weekly = routine
            .as_ref()
            .and_then(|item| frequency_for_recurrence(&item.recurrence));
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
        cx.notify();
    }

    fn load_instruction(
        &mut self,
        routine: RoutineDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.instruction_load_task = None;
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
                    match result {
                        Ok((revision, instruction)) if revision == routine.revision => {
                            this.instruction_loaded = true;
                            this.instruction_editable = instruction.is_some();
                            this.instruction_input.update(cx, |input, cx| {
                                input.set_value(instruction.unwrap_or_default(), window, cx);
                            });
                        }
                        _ => {
                            use gpui_component::WindowExt as _;
                            let retry = cx.weak_entity();
                            window.push_notification(
                                gpui_component::notification::Notification::new()
                                    .id1::<Self>("routine-instruction")
                                    .message("Couldn’t load routine instruction.")
                                    .action(move |_, _, cx| {
                                        let retry = retry.clone();
                                        let routine = routine.clone();
                                        let notification = cx.weak_entity();
                                        Button::new("retry-routine-instruction")
                                            .label("Retry")
                                            .on_click(move |_, window, cx| {
                                                notification
                                                    .update(cx, |notice, cx| {
                                                        notice.dismiss(window, cx)
                                                    })
                                                    .ok();
                                                retry
                                                    .update(cx, |view, cx| {
                                                        if view.selection == selection
                                                            && view.editor_open
                                                        {
                                                            view.load_instruction(
                                                                routine.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        }
                                                    })
                                                    .ok();
                                            })
                                    }),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
    }

    pub(super) fn discard_failed_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mutation_busy {
            return;
        }
        let pending_save = self.pending_command.as_ref().is_some_and(|command| {
            matches!(command, PendingCommand::Create(_) | PendingCommand::Edit(_))
        });
        if pending_save || self.pending_author.is_some() {
            use gpui_component::WindowExt as _;
            self.pending_command = None;
            self.pending_author = None;
            window.remove_notification::<Self>(cx);
        }
    }

    pub(super) fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.instruction_load_task = None;
        use gpui_component::WindowExt as _;
        window.remove_notification1::<Self>("routine-instruction", cx);
        self.discard_failed_save(window, cx);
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
            draft.weekly = self.weekly;
            draft.frequency_change = self.frequency_change;
            draft.title = self.outcome_input.read(cx).value().to_string();
            draft.time = self.time_input.read(cx).value().to_string();
            draft.instruction = self.instruction_input.read(cx).value().to_string();
            draft.instruction_editable = self.instruction_editable;
        }
        self.editor_open = false;
        self.editing = None;
        self.edit_base_state = EditBaseState::Current;
        self.editor_error = None;
        if let Some(EditorReturnTarget::Focus(focus)) = self.editor_return.take() {
            cx.on_next_frame(window, move |_, window, cx| focus.focus(window, cx));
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

    pub(super) fn cycle_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_failed_save(window, cx);
        let mut targets = self.seat_names.keys().copied().collect::<Vec<_>>();
        targets.sort();
        if targets.is_empty() {
            return;
        }
        let next = self
            .selected_target
            .and_then(|target| targets.iter().position(|id| *id == target))
            .map_or(0, |index| (index + 1) % targets.len());
        self.selected_target = targets.get(next).copied();
        cx.notify();
    }

    pub(super) fn toggle_weekly(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_failed_save(window, cx);
        self.weekly = Some(!self.weekly.unwrap_or(true));
        self.frequency_change = FrequencyChange::UserSelected;
        cx.notify();
    }

    pub(super) fn build_editor_recurrence(
        &self,
        hour: i8,
        minute: i8,
    ) -> Result<Recurrence, &'static str> {
        match (self.weekly, self.editing.as_ref()) {
            (Some(weekly), Some(original)) => match &original.recurrence {
                Recurrence::OneOff { .. } => make_recurrence(weekly, hour, minute)
                    .map_err(|()| "The local time zone is unavailable. Try again later."),
                recurrence => edited_recurring_recurrence(
                    recurrence,
                    weekly,
                    self.frequency_change == FrequencyChange::UserSelected,
                    hour,
                    minute,
                )
                .ok_or("Choose Daily or Weekdays to change this routine's schedule."),
            },
            (Some(weekly), None) => make_recurrence(weekly, hour, minute)
                .map_err(|()| "The local time zone is unavailable. Try again later."),
            (None, Some(original)) => unchanged_one_off(&original.recurrence, hour, minute)
                .ok_or("Choose Daily or Weekdays to change this one-off time."),
            (None, None) => Err("Choose a recurrence before saving this routine."),
        }
    }

    pub(super) fn editor_recurrence(
        &mut self,
        hour: i8,
        minute: i8,
        cx: &mut Context<Self>,
    ) -> Option<Recurrence> {
        self.build_editor_recurrence(hour, minute)
            .map_err(|message| {
                self.editor_error = Some(message);
                cx.notify();
            })
            .ok()
    }
}
