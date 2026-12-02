use super::*;
use crate::toast_stack::ToastWindowExt as _;

fn show_command_error(
    view: gpui::WeakEntity<RoutinesView>,
    selection: ProjectSelection,
    (command, failure): (PendingCommand, Rc<str>),
    window: &mut Window,
    cx: &mut gpui::App,
) {
    window.push_toast(
        crate::toast_stack::Notice::error()
            .id::<RoutinesView>()
            .message(failure.to_string())
            .with_dismiss("dismiss-routine-command")
            .action(move |_, cx| {
                let view = view.clone();
                let notice = cx.weak_entity();
                let command = command.clone();
                let failure = failure.clone();
                crate::theme::toast_retry("retry-routine-command").on_click(move |_, window, cx| {
                    let admitted = view
                        .update(cx, |view, cx| {
                            if view.selection != selection
                                || view.revision_conflict.is_some()
                                || view.pending_command.as_ref() != Some(&command)
                                || !view.can_submit_command(&command)
                                || !view
                                    .mutation_error
                                    .as_ref()
                                    .is_some_and(|live| Rc::ptr_eq(live, &failure))
                            {
                                return false;
                            }
                            view.submit_command(command.clone(), cx);
                            true
                        })
                        .unwrap_or(false);
                    if admitted {
                        notice
                            .update(cx, |notice, cx| notice.dismiss(window, cx))
                            .ok();
                    }
                })
            }),
        cx,
    );
}

fn expired_paused_one_off(recurrence: &Recurrence, enabled: bool, now: Timestamp) -> bool {
    !enabled && matches!(recurrence, Recurrence::OneOff { at } if *at <= now)
}

#[cfg(test)]
#[test]
fn paused_one_off_requires_a_future_instant_at_each_submission() {
    let at = Timestamp::from_utc(jiff::Timestamp::new(2_000_000_000, 0).unwrap()).unwrap();
    let before = Timestamp::from_utc(jiff::Timestamp::new(1_999_999_999, 0).unwrap()).unwrap();
    let after = Timestamp::from_utc(jiff::Timestamp::new(2_000_000_001, 0).unwrap()).unwrap();
    let recurrence = Recurrence::OneOff { at };
    assert!(!expired_paused_one_off(&recurrence, false, before));
    assert!(expired_paused_one_off(&recurrence, false, at));
    assert!(expired_paused_one_off(&recurrence, false, after));
    assert!(!expired_paused_one_off(&recurrence, true, after));
}

impl RoutinesView {
    pub(super) fn matches_author_draft(&self, author: &PendingAuthor, cx: &Context<Self>) -> bool {
        self.outcome_input.read(cx).value().trim() == author.title
            && (author.editing.is_some() || self.create_enabled == author.enabled)
            && self.instruction_input.read(cx).value() == author.instruction
            && self.selected_target == Some(author.target)
            && parse_clock(&self.time_input.read(cx).value()).is_some_and(|(hour, minute)| {
                self.build_editor_recurrence(hour, minute, cx).as_ref() == Ok(&author.recurrence)
            })
    }

    fn matches_edit_draft(&self, input: &EditRoutineInput, cx: &Context<Self>) -> bool {
        self.outcome_input.read(cx).value().trim() == input.definition.work.outcome
            && self
                .pending_author
                .as_ref()
                .is_none_or(|author| self.matches_author_draft(author, cx))
            && self.selected_target == Some(input.definition.target)
            && parse_clock(&self.time_input.read(cx).value()).is_some_and(|(hour, minute)| {
                self.build_editor_recurrence(hour, minute, cx).as_ref()
                    == Ok(&input.definition.recurrence)
            })
    }

    pub(super) fn pause_or_resume(&mut self, routine: &RoutineDefinition, cx: &mut Context<Self>) {
        let input = SetRoutinePausedInput {
            routine: routine.id,
            expected_revision: routine.revision,
            paused_at: Timestamp::now(),
            paused: routine.enabled,
        };
        self.submit_command(PendingCommand::Pause(input), cx);
    }

    pub(super) fn delete(&mut self, routine: &RoutineDefinition, cx: &mut Context<Self>) {
        let input = DeleteRoutineInput {
            routine: routine.id,
            expected_revision: routine.revision,
            deleted_at: Timestamp::now(),
        };
        self.submit_command(PendingCommand::Delete(input), cx);
    }

    pub(super) fn run_now(
        &mut self,
        routine: &RoutineDefinition,
        selection: ProjectSelection,
        cx: &mut Context<Self>,
    ) {
        if self.selection != selection
            || !self
                .state
                .rows
                .iter()
                .any(|current| current.id == routine.id && current.revision == routine.revision)
        {
            return;
        }
        let last_run = self.state.last_runs.get(&routine.id).copied().flatten();
        let queued = accepted_run_is_queued(
            self.accepted_runs.get(&routine.id).copied(),
            self.selection,
            routine.id,
            last_run,
        );
        if run_now_blocked_reason(self.commands_blocked(), queued).is_some() {
            return;
        }

        let command_id = CommandId::new();
        let requested_at = Timestamp::now();
        let occurrence = Occurrence {
            id: OccurrenceId::new(),
            key: OccurrenceKey::RunNow {
                command: command_id,
            },
            routine: routine.id,
            routine_revision: routine.revision,
            timing: OccurrenceTiming::RunNow { requested_at },
            disposition: OccurrenceDisposition::Pending,
            task: Some(TaskId::new()),
            wake: Some(WakeId::new()),
            run: None,
            created_at: requested_at,
            started_at: None,
            finished_at: None,
            result: None,
        };
        self.submit_command(PendingCommand::RunNow(occurrence), cx);
    }

    pub(super) fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(routine) = self.confirm_delete.take() else {
            return;
        };
        self.delete(&routine, cx);
    }

    pub(super) fn begin_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_save_blocked() {
            return;
        }
        if self.conflict_draft.as_ref().is_some_and(|draft| {
            self.editing.as_ref().map(|editing| editing.id) != Some(draft.editing.id)
        }) {
            self.editor_error =
                Some("Review or discard the preserved draft before saving another routine.");
            cx.notify();
            return;
        }
        if self.edit_base_state == EditBaseState::Stale {
            self.editor_error = Some(
                "The current routine version is not visible yet. Close this draft and locate the current routine before saving.",
            );
            cx.notify();
            return;
        }
        let title = self.outcome_input.read(cx).value().to_string();
        let time_text = self.time_input.read(cx).value().to_string();
        let Some(target) = self.selected_target else {
            self.editor_error = Some("Add a seat to this project before creating a routine.");
            cx.notify();
            return;
        };
        let Some((hour, minute)) = parse_clock(&time_text) else {
            self.time_error_visible = true;
            self.editor_error = None;
            cx.notify();
            return;
        };
        if title.trim().is_empty() {
            self.editor_error = Some("Add a name for this routine.");
            cx.notify();
            return;
        }
        let Some(recurrence) = self.editor_recurrence(hour, minute, cx) else {
            return;
        };
        if self.editing.is_none()
            && expired_paused_one_off(&recurrence, self.create_enabled, Timestamp::now())
        {
            self.editor_error = Some("Choose a future time for a paused one-off routine.");
            cx.notify();
            return;
        }
        if !self.instruction_editable {
            let Some(mut original) = self.editing.clone() else {
                return;
            };
            let Some(revision) = original.revision.next() else {
                self.editor_error = Some("This routine has reached its revision limit.");
                cx.notify();
                return;
            };
            let expected_revision = original.revision;
            original.revision = revision;
            original.target = target;
            original.work.outcome = title.trim().to_owned();
            original.recurrence = recurrence;
            original.next_due = None;
            self.discard_failed_save(window, cx);
            self.editor_error = None;
            self.submit_command(
                PendingCommand::Edit(EditRoutineInput {
                    routine: original.id,
                    expected_revision,
                    scheduled_at: Timestamp::now(),
                    definition: original,
                }),
                cx,
            );
            return;
        }
        let instruction = self.instruction_input.read(cx).value().to_string();
        if instruction.trim().is_empty() {
            self.editor_error = Some("Describe the work this routine should run.");
            cx.notify();
            return;
        }
        if self
            .editing
            .as_ref()
            .is_some_and(|item| item.revision.next().is_none())
        {
            self.editor_error = Some("This routine has reached its revision limit.");
            cx.notify();
            return;
        }
        self.discard_failed_save(window, cx);
        self.editor_error = None;
        let author = PendingAuthor {
            editor_intent: self
                .editor_dialog
                .as_ref()
                .map(|(_, intent)| intent.clone()),
            selection: self.selection,
            request: CommandId::new(),
            instruction,
            target,
            title: title.trim().to_owned(),
            recurrence,
            editing: self.editing.clone(),
            enabled: self.create_enabled,
        };
        self.pending_author = Some(author.clone());
        self.author_new_routine(author, cx);
    }

    pub(super) fn author_new_routine(&mut self, author: PendingAuthor, cx: &mut Context<Self>) {
        let selection = author.selection;
        let data = self.data.clone();
        let project = self.data.project();
        self.mutation_busy = true;
        self.editor_error = None;
        self.save_failure = None;
        self.stale_save_failure = None;
        let window_handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let artifact = data
                .author_routine_input(selection, author.request, author.instruction.clone())
                .await;
            // The view or window may already be closed.
            let show_error = this
                .update(cx, |view, cx| {
                    if view.selection != selection {
                        return None;
                    }
                    if artifact.selection != selection || artifact.request != author.request {
                        return None;
                    }
                    let Ok(pins) = artifact.result else {
                        view.mutation_busy = false;
                        let current_editor = view.editor_open
                            && view
                                .editor_dialog
                                .as_ref()
                                .zip(author.editor_intent.as_ref())
                                .is_some_and(|((_, current), submitted)| {
                                    Rc::ptr_eq(current, submitted)
                                });
                        let retry = current_editor && view.matches_author_draft(&author, cx);
                        if !retry {
                            view.pending_author = None;
                        }
                        view.save_failure = retry.then(|| Rc::new(()));
                        view.stale_save_failure = (current_editor && !retry).then(|| Rc::new(()));
                        cx.notify();
                        return Some((
                            view.save_failure.clone(),
                            view.pending_command.clone(),
                            view.pending_author.as_ref().map(|author| author.request),
                            view.stale_save_failure.clone(),
                        ));
                    };
                    if author.editing.is_none()
                        && expired_paused_one_off(
                            &author.recurrence,
                            author.enabled,
                            Timestamp::now(),
                        )
                    {
                        view.mutation_busy = false;
                        view.pending_author = None;
                        if view.editor_open
                            && view
                                .editor_dialog
                                .as_ref()
                                .zip(author.editor_intent.as_ref())
                                .is_some_and(|((_, current), submitted)| {
                                    Rc::ptr_eq(current, submitted)
                                })
                        {
                            view.editor_error =
                                Some("Choose a future time for a paused one-off routine.");
                        }
                        cx.notify();
                        return None;
                    }
                    let command = if let Some(mut original) = author.editing {
                        let Some(revision) = original.revision.next() else {
                            view.mutation_busy = false;
                            view.editor_error =
                                Some("This routine has reached its revision limit.");
                            cx.notify();
                            return None;
                        };
                        let expected_revision = original.revision;
                        original.revision = revision;
                        original.target = author.target;
                        original.work.outcome = author.title;
                        original.work.payload = pins;
                        original.recurrence = author.recurrence;
                        original.next_due = None;
                        PendingCommand::Edit(EditRoutineInput {
                            routine: original.id,
                            expected_revision,
                            scheduled_at: Timestamp::now(),
                            definition: original,
                        })
                    } else {
                        let Ok(scope) = Scope::new(project, None, None) else {
                            view.mutation_busy = false;
                            view.mutation_error =
                                Some(Rc::from("Couldn't prepare the routine. Try again."));
                            cx.notify();
                            return None;
                        };
                        PendingCommand::Create(CreateRoutineInput {
                            scheduled_at: Timestamp::now(),
                            definition: RoutineDefinition {
                                id: RoutineId::new(),
                                revision: RoutineRevision::FIRST,
                                scope,
                                target: author.target,
                                work: PinnedRoutineWork {
                                    outcome: author.title,
                                    done_condition: "The requested work is complete.".to_owned(),
                                    payload: pins,
                                },
                                recurrence: author.recurrence,
                                enabled: author.enabled,
                                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                                paused_ranges: Vec::new(),
                                next_due: None,
                            },
                        })
                    };
                    view.mutation_busy = false;
                    view.submit_command(command, cx);
                    None
                })
                .ok()
                .flatten();
            if let Some(retry) = show_error {
                cx.update_window(window_handle, |_, window, cx| {
                    super::editor::show_save_error(this, selection, retry, window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn editor_retry_matches(&self, cx: &Context<Self>) -> bool {
        match self.pending_command.as_ref() {
            Some(PendingCommand::Edit(input)) => self.matches_edit_draft(input, cx),
            Some(PendingCommand::Create(_)) | None => self
                .pending_author
                .as_ref()
                .is_some_and(|author| self.matches_author_draft(author, cx)),
            _ => false,
        }
    }

    pub(super) fn retry_save(
        &mut self,
        selection: ProjectSelection,
        (failure, command, author): (&Rc<()>, &Option<PendingCommand>, Option<CommandId>),
        cx: &mut Context<Self>,
    ) -> bool {
        if self.selection != selection
            || !self.editor_open
            || !self
                .editor_dialog
                .as_ref()
                .is_some_and(|(owner, _)| owner.is_some())
            || self.mutation_busy
            || !self
                .save_failure
                .as_ref()
                .is_some_and(|live| Rc::ptr_eq(live, failure))
            || &self.pending_command != command
            || self.pending_author.as_ref().map(|author| author.request) != author
            || !self.editor_retry_matches(cx)
        {
            return false;
        }
        if self.pending_author.as_ref().is_some_and(|author| {
            author.editing.is_none()
                && expired_paused_one_off(&author.recurrence, author.enabled, Timestamp::now())
        }) {
            self.save_failure = None;
            self.pending_command = None;
            self.pending_author = None;
            self.editor_error = Some("Choose a future time for a paused one-off routine.");
            cx.notify();
            return true;
        }
        self.retry_command(cx);
        true
    }

    pub(super) fn retry_command(&mut self, cx: &mut Context<Self>) {
        if let Some(mut command) = self.pending_command.clone() {
            if let PendingCommand::Create(input) = &mut command
                && !input.definition.enabled
            {
                let now = Timestamp::now();
                if expired_paused_one_off(
                    &input.definition.recurrence,
                    input.definition.enabled,
                    now,
                ) {
                    self.pending_command = None;
                    self.pending_author = None;
                    self.mutation_error = Some(Rc::from(
                        "Choose a future time for a paused one-off routine.",
                    ));
                    cx.notify();
                    return;
                }
                input.scheduled_at = now;
                self.pending_command = Some(command.clone());
            }
            self.submit_command(command, cx);
        } else if let Some(author) = self.pending_author.clone() {
            self.author_new_routine(author, cx);
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keeps command dispatch and matching completion handling together."
    )]
    pub(super) fn submit_command(&mut self, command: PendingCommand, cx: &mut Context<Self>) {
        if !self.can_submit_command(&command) {
            return;
        }

        let edited_routine = match &command {
            PendingCommand::Edit(input) => Some(input.routine),
            _ => None,
        };
        let conflict_draft = edited_routine.and_then(|_| self.conflict_draft_snapshot(cx));
        self.pending_command = Some(command.clone());
        self.mutation_busy = true;
        self.mutation_error = None;
        self.save_failure = None;
        self.stale_save_failure = None;
        if self.conflict_draft.is_none() {
            self.revision_conflict = None;
        }
        self.edit_base_state = EditBaseState::Current;
        let selection = self.selection;
        let accepted_run = match &command {
            PendingCommand::RunNow(input) => Some(AcceptedRoutineRun {
                selection,
                routine: input.routine,
                occurrence: input.id,
            }),
            _ => None,
        };
        let data = self.data.clone();
        let window_handle = self.window_handle;
        let editor_intent = self
            .pending_author
            .as_ref()
            .and_then(|author| author.editor_intent.clone())
            .or_else(|| {
                self.editor_dialog
                    .as_ref()
                    .map(|(_, intent)| intent.clone())
            });
        cx.spawn(async move |this, cx| {
            let submitted = command.clone();
            let is_save = matches!(submitted, PendingCommand::Create(_) | PendingCommand::Edit(_));
            let result = match command {
                PendingCommand::Pause(input) => data.set_routine_paused(selection, input).await,
                PendingCommand::Delete(input) => data.delete_routine(selection, input).await,
                PendingCommand::RunNow(input) => {
                    data.run_routine_now(selection, input).await.map(|_| ())
                }
                PendingCommand::Create(input) => data.create_routine(selection, input).await,
                PendingCommand::Edit(input) => data.edit_routine(selection, input).await,
            };
            // The view or window may already be closed.
            let outcome = this.update(cx, move |view, cx| {
                let matches_pending = view.pending_command.as_ref() == Some(&submitted);
                if view.selection != selection || !matches_pending {
                    return (None, None, None);
                }
                let mut closed_owner = None;
                let current_editor = view.editor_dialog.as_ref().zip(editor_intent.as_ref())
                    .is_some_and(|((_, current), submitted)| Rc::ptr_eq(current, submitted));
                let draft_changed = match &submitted {
                    PendingCommand::Create(_) => view.pending_author.as_ref()
                        .is_some_and(|author| !view.matches_author_draft(author, cx)),
                    PendingCommand::Edit(input) => !view.matches_edit_draft(input, cx),
                    _ => false,
                };
                view.mutation_busy = false;
                match result {
                    Ok(()) => {
                        view.pending_command = None;
                        if is_save {
                            view.pending_author = None;
                            if view.editor_open && current_editor && draft_changed {
                                match &submitted {
                                    PendingCommand::Create(input) => view.editing = Some(input.definition.clone()),
                                    PendingCommand::Edit(input) => view.editing = Some(input.definition.clone()),
                                    _ => {}
                                }
                            } else if current_editor {
                                view.editor_open = false;
                                closed_owner = view.editor_dialog.take().and_then(|(owner, _)| owner);
                            }
                        }
                        if let Some(accepted_run) = accepted_run {
                            view.accepted_runs
                                .insert(accepted_run.routine, accepted_run);
                        }
                        view.clear_resolved_conflict_draft(edited_routine);
                        view.reload(cx);
                    }
                    Err(error)
                        if matches!(&error, ProjectCommandError::Runtime(error) if error.is_revision_conflict()) =>
                    {
                        view.pending_command = None;
                        view.refresh_after_revision_conflict(edited_routine, conflict_draft, cx);
                    }
                    Err(_) => {
                        if is_save {
                            let retry = view.editor_open && current_editor && !draft_changed;
                            if !retry {
                                view.pending_command = None;
                                view.pending_author = None;
                            }
                            view.save_failure = retry.then(|| Rc::new(()));
                            view.stale_save_failure = (view.editor_open && current_editor && draft_changed)
                                .then(|| Rc::new(()));
                            cx.notify();
                            return (Some((
                                view.save_failure.clone(),
                                view.pending_command.clone(),
                                view.pending_author.as_ref().map(|author| author.request),
                                view.stale_save_failure.clone(),
                            )), None, None);
                        }
                        let failure: Rc<str> = Rc::from("Couldn’t change the routine.");
                        view.mutation_error = Some(failure.clone());
                        cx.notify();
                        return (None, None, Some((submitted, failure)));
                    }
                }
                (None, closed_owner, None)
            }).ok();
            if let Some((retry, owner, failure)) = outcome {
                cx.update_window(window_handle, |_, window, cx| {
                    if let Some(owner) = owner {
                        use gpui_component::WindowExt as _;
                        window.close_owned_dialog(&owner, cx);
                    }
                    if let Some(retry) = retry {
                        super::editor::show_save_error(this, selection, retry, window, cx);
                    } else if let Some(failure) = failure {
                        show_command_error(this, selection, failure, window, cx);
                    }
                }).ok();
            }
        })
        .detach();
        cx.notify();
    }
}
