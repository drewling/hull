use super::*;

impl RoutinesView {
    pub(super) fn pause_or_resume(&mut self, routine: &RoutineDefinition, cx: &mut Context<Self>) {
        let input = SetRoutinePausedInput {
            command_id: CommandId::new(),
            routine: routine.id,
            expected_revision: routine.revision,
            paused_at: Timestamp::now(),
            paused: routine.enabled,
        };
        self.submit_command(PendingCommand::Pause(input), cx);
    }

    pub(super) fn delete(&mut self, routine: &RoutineDefinition, cx: &mut Context<Self>) {
        let input = DeleteRoutineInput {
            command_id: CommandId::new(),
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
            obligation: Some(QueueItemId::new()),
            wake: Some(WakeId::new()),
            run: None,
            created_at: requested_at,
            delivered_at: None,
            started_at: None,
            finished_at: None,
            result: None,
        };
        self.submit_command(
            PendingCommand::RunNow(RunRoutineNowInput {
                command_id,
                routine: routine.id,
                expected_revision: routine.revision,
                requested_at,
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

    pub(super) fn begin_save(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.commands_blocked() {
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
        if let Some(original) = self.editing.clone() {
            self.save_edit(&original, target, title.trim(), recurrence, cx);
        } else {
            let instruction = self.instruction_input.read(cx).value().to_string();
            if instruction.trim().is_empty() {
                self.editor_error = Some("Describe the work this routine should run.");
                cx.notify();
                return;
            }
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
            command_id: CommandId::new(),
            routine: original.id,
            expected_revision: original.revision,
            scheduled_at: Timestamp::now(),
            definition,
        };
        self.editor_open = false;
        self.submit_command(PendingCommand::Edit(input), cx);
    }

    pub(super) fn author_new_routine(&mut self, author: PendingAuthor, cx: &mut Context<Self>) {
        let selection = author.selection;
        let data = self.data.clone();
        let project = self.data.project();
        self.mutation_busy = true;
        self.editor_error = None;
        self.editor_open = false;
        cx.spawn(async move |this, cx| {
            let artifact = data
                .author_routine_input(selection, author.request, author.instruction.clone())
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.selection != selection {
                    return;
                }
                if artifact.selection != selection || artifact.request != author.request {
                    return;
                }
                let Ok(pins) = artifact.result else {
                    view.mutation_busy = false;
                    view.mutation_error =
                        Some("Couldn't save the routine input. Retry the same request.");
                    cx.notify();
                    return;
                };
                let Ok(recurrence) = make_recurrence(author.weekly, author.hour, author.minute)
                else {
                    view.mutation_busy = false;
                    view.mutation_error = Some("Routine time zone is unavailable.");
                    cx.notify();
                    return;
                };
                let Ok(scope) = Scope::new(project, None, None) else {
                    view.mutation_busy = false;
                    view.mutation_error = Some("Couldn't prepare the routine. Try again.");
                    cx.notify();
                    return;
                };
                let definition = RoutineDefinition {
                    id: RoutineId::new(),
                    revision: RoutineRevision::FIRST,
                    scope,
                    target: author.target,
                    work: PinnedRoutineWork {
                        outcome: author.title,
                        done_condition: "The requested work is complete.".to_owned(),
                        payload: pins.payload,
                        source_revision: pins.source_revision,
                    },
                    recurrence,
                    enabled: true,
                    missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                    paused_ranges: Vec::new(),
                    next_due: None,
                };
                let input = CreateRoutineInput {
                    command_id: CommandId::new(),
                    scheduled_at: Timestamp::now(),
                    definition,
                };
                view.pending_author = None;
                view.mutation_busy = false;
                view.submit_command(PendingCommand::Create(input), cx);
            });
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

    #[allow(
        clippy::too_many_lines,
        reason = "Keeps command dispatch and matching completion handling together."
    )]
    pub(super) fn submit_command(&mut self, command: PendingCommand, cx: &mut Context<Self>) {
        if !self.can_submit_command(command.command_id()) {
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
                routine: input.routine,
                occurrence: input.occurrence.id,
            }),
            _ => None,
        };
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let (outcome_selection, command_id, result) = match command {
                PendingCommand::Pause(input) => {
                    let outcome = data.set_routine_paused(selection, input).await;
                    (
                        outcome.selection,
                        outcome.command_id,
                        outcome.result.map(|_| ()),
                    )
                }
                PendingCommand::Delete(input) => {
                    let outcome = data.delete_routine(selection, input).await;
                    (
                        outcome.selection,
                        outcome.command_id,
                        outcome.result.map(|_| ()),
                    )
                }
                PendingCommand::RunNow(input) => {
                    let outcome = data.run_routine_now(selection, input).await;
                    (
                        outcome.selection,
                        outcome.command_id,
                        outcome.result.map(|_| ()),
                    )
                }
                PendingCommand::Create(input) => {
                    let outcome = data.create_routine(selection, input).await;
                    (
                        outcome.selection,
                        outcome.command_id,
                        outcome.result.map(|_| ()),
                    )
                }
                PendingCommand::Edit(input) => {
                    let outcome = data.edit_routine(selection, input).await;
                    (
                        outcome.selection,
                        outcome.command_id,
                        outcome.result.map(|_| ()),
                    )
                }
            };
            let _ = this.update(cx, move |view, cx| {
                let matches_pending = view
                    .pending_command
                    .as_ref()
                    .is_some_and(|pending| pending.command_id() == command_id);
                if view.selection != outcome_selection || !matches_pending {
                    return;
                }
                view.mutation_busy = false;
                match result {
                    Ok(()) => {
                        view.pending_command = None;
                        if let Some(accepted_run) = accepted_run {
                            view.accepted_runs
                                .insert(accepted_run.routine, accepted_run);
                        }
                        view.clear_resolved_conflict_draft(edited_routine);
                        view.reload(cx);
                    }
                    Err(error) if is_routine_revision_conflict(&error) => {
                        view.pending_command = None;
                        view.refresh_after_revision_conflict(edited_routine, conflict_draft, cx);
                    }
                    Err(_) => {
                        view.mutation_error =
                            Some("Routine change failed. Retry the same command.");
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }
}
