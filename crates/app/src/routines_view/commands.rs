use super::*;
use crate::theme::ActiveHullTheme as _;
use gpui_component::WindowExt as _;

fn show_save_error(
    view: gpui::WeakEntity<RoutinesView>,
    selection: ProjectSelection,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    window.push_notification(
        gpui_component::notification::Notification::new()
            .id::<RoutinesView>()
            .message("Couldn’t save routine.")
            .autohide(false)
            .h(px(crate::theme::ERROR_TOAST_HEIGHT))
            .bg(cx.hull_theme().bg)
            .action(move |_, _, cx| {
                let view = view.clone();
                let notification = cx.weak_entity();
                Button::new("retry-routine-save")
                    .label("Retry")
                    .on_click(move |_, window, cx| {
                        notification
                            .update(cx, |notice, cx| notice.dismiss(window, cx))
                            .ok();
                        view.update(cx, |view, cx| {
                            if view.selection == selection {
                                view.retry_command(cx);
                            }
                        })
                        .ok();
                    })
            }),
        cx,
    );
}

impl RoutinesView {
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

    pub(super) fn run_now(&mut self, routine: &RoutineDefinition, cx: &mut Context<Self>) {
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
        self.submit_command(
            PendingCommand::RunNow(RunRoutineNowInput {
                occurrence,
                title: routine.work.outcome.clone(),
            }),
            cx,
        );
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
            self.editor_error = Some("Enter a valid local time, such as 09:00.");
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
        let instruction = self.instruction_input.read(cx).value().to_string();
        if self.editing.is_none() && instruction.trim().is_empty() {
            self.editor_error = Some("Describe the work this routine should run.");
            cx.notify();
            return;
        }
        self.pending_command = None;
        self.pending_author = None;
        self.editor_error = None;
        window.remove_notification::<Self>(cx);
        if let Some(original) = self.editing.clone() {
            self.save_edit(&original, target, title.trim(), recurrence, cx);
        } else {
            let author = PendingAuthor {
                selection: self.selection,
                request: CommandId::new(),
                instruction,
                target,
                title: title.trim().to_owned(),
                hour,
                minute,
                weekly: self.weekly.unwrap_or(false),
            };
            self.pending_author = Some(author.clone());
            self.author_new_routine(author, cx);
        }
    }

    pub(super) fn save_edit(
        &mut self,
        original: &RoutineDefinition,
        target: SeatId,
        title: &str,
        recurrence: Recurrence,
        cx: &mut Context<Self>,
    ) {
        let Some(revision) = original.revision.next() else {
            self.editor_error = Some("This routine has reached its revision limit.");
            cx.notify();
            return;
        };
        let mut definition = (*original).clone();
        definition.revision = revision;
        definition.target = target;
        title.clone_into(&mut definition.work.outcome);
        definition.recurrence = recurrence;
        definition.next_due = None;
        let input = EditRoutineInput {
            routine: original.id,
            expected_revision: original.revision,
            scheduled_at: Timestamp::now(),
            definition,
        };
        self.submit_command(PendingCommand::Edit(input), cx);
    }

    pub(super) fn author_new_routine(&mut self, author: PendingAuthor, cx: &mut Context<Self>) {
        let selection = author.selection;
        let data = self.data.clone();
        let project = self.data.project();
        self.mutation_busy = true;
        self.editor_error = None;
        let window_handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let artifact = data
                .author_routine_input(selection, author.request, author.instruction.clone())
                .await;
            // The view or window may already be closed.
            let show_error = this
                .update(cx, |view, cx| {
                    if view.selection != selection {
                        return false;
                    }
                    if artifact.selection != selection || artifact.request != author.request {
                        return false;
                    }
                    let Ok(pins) = artifact.result else {
                        view.mutation_busy = false;
                        cx.notify();
                        return true;
                    };
                    let Ok(recurrence) = make_recurrence(author.weekly, author.hour, author.minute)
                    else {
                        view.mutation_busy = false;
                        view.mutation_error = Some("Routine time zone is unavailable.");
                        cx.notify();
                        return false;
                    };
                    let Ok(scope) = Scope::new(project, None, None) else {
                        view.mutation_busy = false;
                        view.mutation_error = Some("Couldn't prepare the routine. Try again.");
                        cx.notify();
                        return false;
                    };
                    let definition = RoutineDefinition {
                        id: RoutineId::new(),
                        revision: RoutineRevision::FIRST,
                        scope,
                        target: author.target,
                        work: PinnedRoutineWork {
                            outcome: author.title,
                            done_condition: "The requested work is complete.".to_owned(),
                            payload: pins,
                        },
                        recurrence,
                        enabled: true,
                        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                        paused_ranges: Vec::new(),
                        next_due: None,
                    };
                    let input = CreateRoutineInput {
                        scheduled_at: Timestamp::now(),
                        definition,
                    };
                    view.pending_author = None;
                    view.mutation_busy = false;
                    view.submit_command(PendingCommand::Create(input), cx);
                    false
                })
                .unwrap_or(false);
            if show_error {
                cx.update_window(window_handle, |_, window, cx| {
                    show_save_error(this, selection, window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn retry_command(&mut self, cx: &mut Context<Self>) {
        if let Some(command) = self.pending_command.clone() {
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
        if self.conflict_draft.is_none() {
            self.revision_conflict = None;
        }
        self.edit_base_state = EditBaseState::Current;
        let selection = self.selection;
        let accepted_run = match &command {
            PendingCommand::RunNow(input) => Some(AcceptedRoutineRun {
                selection,
                routine: input.occurrence.routine,
                occurrence: input.occurrence.id,
            }),
            _ => None,
        };
        let data = self.data.clone();
        let window_handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let submitted = command.clone();
            let is_save = matches!(submitted, PendingCommand::Create(_) | PendingCommand::Edit(_));
            let (outcome_selection, result) = match command {
                PendingCommand::Pause(input) => {
                    let outcome = data.set_routine_paused(selection, input).await;
                    (outcome.selection, outcome.result)
                }
                PendingCommand::Delete(input) => {
                    let outcome = data.delete_routine(selection, input).await;
                    (outcome.selection, outcome.result)
                }
                PendingCommand::RunNow(input) => {
                    let outcome = data.run_routine_now(selection, input).await;
                    (outcome.selection, outcome.result.map(|_| ()))
                }
                PendingCommand::Create(input) => {
                    let outcome = data.create_routine(selection, input).await;
                    (outcome.selection, outcome.result)
                }
                PendingCommand::Edit(input) => {
                    let outcome = data.edit_routine(selection, input).await;
                    (outcome.selection, outcome.result)
                }
            };
            // The view or window may already be closed.
            let show_error = this.update(cx, move |view, cx| {
                let matches_pending = view.pending_command.as_ref() == Some(&submitted);
                if view.selection != outcome_selection || !matches_pending {
                    return false;
                }
                view.mutation_busy = false;
                match result {
                    Ok(()) => {
                        view.pending_command = None;
                        if is_save {
                            view.editor_open = false;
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
                            cx.notify();
                            return true;
                        }
                        view.mutation_error =
                            Some("Routine change failed. Retry the same command.");
                        cx.notify();
                    }
                }
                false
            }).unwrap_or(false);
            if show_error {
                cx.update_window(window_handle, |_, window, cx| {
                    show_save_error(this, selection, window, cx);
                }).ok();
            }
        })
        .detach();
        cx.notify();
    }
}
