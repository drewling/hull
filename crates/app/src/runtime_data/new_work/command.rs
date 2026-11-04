use gpui::{AppContext, Context, Window};
use hull_core::{CommandId, ProjectId, SeatId, TaskId};

use super::{
    NewWorkComposer, QueuedRoutineIntent, QueuedWork, RosterAuthority, StartedWork, WorkDraft,
    WorkStartOutcome,
};
use crate::shell::runtime_data::{RuntimeProjectData, SeatMessageResult};

fn clear_accepted_routine_draft(draft: Option<&mut WorkDraft>, submitted_ask: &str) -> bool {
    let Some(draft) = draft else {
        return false;
    };
    if draft.ask != submitted_ask || !draft.routine_intent {
        return false;
    }
    draft.ask.clear();
    draft.command_instruction = None;
    draft.routine_intent = false;
    true
}

fn clear_routine_draft_after_result(
    draft: Option<&mut WorkDraft>,
    submitted_ask: &str,
    result: &Result<(SeatId, SeatMessageResult), String>,
) -> bool {
    if matches!(
        result,
        Ok((_, SeatMessageResult::Started(_) | SeatMessageResult::Held))
    ) {
        clear_accepted_routine_draft(draft, submitted_ask)
    } else {
        false
    }
}

fn authored_message_for_started_task(
    pending: Option<&crate::shell::runtime_data::WorkStartPlan>,
    task: TaskId,
) -> Option<hull_core::Message> {
    pending
        .filter(|plan| plan.create.task == task)
        .map(|plan| plan.authored_message.clone())
}

fn started_work(
    project_name: String,
    run: crate::shell::runtime_data::StartedRun,
    authored_message: Option<hull_core::Message>,
) -> StartedWork {
    StartedWork {
        project_name,
        run,
        authored_message,
    }
}

pub(super) fn work_input(
    draft: &WorkDraft,
    owner: SeatId,
) -> Option<hull_runtime::CreateWorkInput> {
    let project = draft.project?;
    let ask = draft.ask.trim();
    if ask.is_empty() {
        return None;
    }
    Some(hull_runtime::CreateWorkInput {
        command_id: CommandId::new(),
        task: TaskId::new(),
        scope: hull_core::Scope::new(project, None, None).ok()?,
        title: task_title(ask),
        outcome: ask.to_owned(),
        done_condition: "The requested work is complete and verified.".to_owned(),
        first_obligation: hull_core::QueueItemId::new(),
        owner,
        source_revision: None,
    })
}

pub(super) fn work_start_plan(
    draft: &WorkDraft,
    owner: SeatId,
) -> Option<crate::shell::runtime_data::WorkStartPlan> {
    use hull_core::{AttemptId, ContentBlock, Message, MessageId, Role, RunId};

    let create = work_input(draft, owner)?;
    Some(crate::shell::runtime_data::WorkStartPlan {
        create,
        seat_request_id: CommandId::new(),
        explicit_seat: draft.seat,
        authored_message: Message::new(
            MessageId::new(),
            Role::User,
            draft.command_instruction.as_ref().map_or_else(
                || {
                    vec![ContentBlock::Text {
                        text: draft.ask.trim().to_owned(),
                    }]
                },
                |instruction| {
                    vec![
                        ContentBlock::Text {
                            text: instruction.clone(),
                        },
                        ContentBlock::Text {
                            text: draft.ask.trim().to_owned(),
                        },
                    ]
                },
            ),
        ),
        pin_command: CommandId::new(),
        run: RunId::new(),
        attempt: AttemptId::new(),
        generate_command: CommandId::new(),
    })
}

fn task_title(ask: &str) -> String {
    let first_line = ask.lines().next().unwrap_or(ask).trim();
    let mut title = first_line
        .chars()
        .take(super::MAX_TITLE_CHARS)
        .collect::<String>();
    if ask.lines().count() > 1 || first_line.chars().count() > super::MAX_TITLE_CHARS {
        title.push('…');
    }
    title
}

impl NewWorkComposer {
    pub(super) fn schedule(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.status.selected_project else {
            self.show_routine_error("Choose a project before selecting routine intent.", cx);
            return;
        };
        let draft = self.drafts.entry(project).or_insert_with(|| WorkDraft {
            project: Some(project),
            ..WorkDraft::default()
        });
        draft.routine_intent = true;
        self.status.error = None;
        cx.notify();
    }

    fn show_routine_error(&mut self, message: &str, cx: &mut Context<Self>) {
        self.status.error = Some(message.to_owned());
        self.submit_attempted = true;
        cx.notify();
    }

    pub(super) fn begin_submit(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if matches!(
            self.voice_state,
            super::voice::VoiceState::Starting
                | super::voice::VoiceState::CancellingStart
                | super::voice::VoiceState::Recording { .. }
                | super::voice::VoiceState::Transcribing { .. }
        ) {
            self.status.error = Some(
                "Stop or cancel voice capture before starting work. Review the draft before running it."
                    .to_owned(),
            );
            cx.notify();
            return;
        }
        if self.status.submitting {
            return;
        }
        if let Some(reason) = self.model_picker.read(cx).submission_blocker() {
            self.status.error = Some(reason.to_owned());
            cx.notify();
            return;
        }
        self.submit_attempted = true;
        let Some(project) = self.status.selected_project else {
            self.status.error = Some("Choose a project before starting work.".to_owned());
            cx.notify();
            return;
        };
        let Some(draft) = self.drafts.get(&project).cloned() else {
            return;
        };
        if draft
            .validation_reason(self.status.projects_loaded, true)
            .is_some()
        {
            self.status.error = None;
            cx.notify();
            return;
        }
        if draft.routine_intent {
            self.submit_routine_intent(project, draft.ask, draft.seat, cx);
            return;
        }
        if self.status.roster_authority == RosterAuthority::Loading {
            self.status.error =
                Some("Available seats are still loading. Try again shortly.".into());
            cx.notify();
            return;
        }
        if self.status.roster_authority != RosterAuthority::Authoritative {
            self.status.error =
                Some("Project seats could not be confirmed. Retry after reconnecting.".into());
            cx.notify();
            return;
        }
        if self.model_picker_seat().is_none()
            && let Some(reason) = self.data.default_route_presentation().disabled_reason
        {
            self.status.error = Some(reason);
            cx.notify();
            return;
        }
        if draft.ask.trim_start().starts_with('/') && draft.command_instruction.is_none() {
            self.load_prompt_command(project, draft.ask, cx);
            return;
        }
        let plan = if let Some(plan) = self.status.pending.clone() {
            plan
        } else {
            let Some(plan) = work_start_plan(&draft, SeatId::new()) else {
                self.status.error = Some("Add an ask and choose Run now.".to_owned());
                cx.notify();
                return;
            };
            plan
        };
        self.submit(plan, cx);
    }

    fn submit_routine_intent(
        &mut self,
        project: ProjectId,
        ask: String,
        requested_seat: Option<SeatId>,
        cx: &mut Context<Self>,
    ) {
        self.status.submitting = true;
        self.status.error = None;
        self.status.progress = Some("Sending to the project lead…".to_owned());
        let project_name = self
            .status
            .projects
            .iter()
            .find(|item| item.id == project)
            .map_or_else(
                || self.data.project_name().to_owned(),
                |item| item.name.clone(),
            );
        let data: RuntimeProjectData = self.data.for_project(project, project_name.clone());
        let window_handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let result = data
                .send_routine_intent_to_lead(ask.clone(), requested_seat)
                .await;
            let _ = cx.update_window(window_handle, |_, window, app| {
                let _ = this.update(app, |this, cx| {
                    this.status.submitting = false;
                    this.status.progress = None;
                    let current_editor = this.open && this.status.selected_project == Some(project);
                    let submitted_draft_is_current = this
                        .drafts
                        .get(&project)
                        .is_some_and(|draft| draft.ask == ask && draft.routine_intent);
                    if !current_editor || !submitted_draft_is_current {
                        clear_routine_draft_after_result(
                            this.drafts.get_mut(&project),
                            &ask,
                            &result,
                        );
                        this.status.routine_notice = Some(match &result {
                            Ok((_, SeatMessageResult::Started(_))) => format!(
                                "Routine request sent to the project lead in {project_name}."
                            ),
                            Ok((_, SeatMessageResult::Compacted)) => format!(
                                "Project lead context compacted in {project_name}. Your routine request was not sent."
                            ),
                            Ok((_, SeatMessageResult::LocalNotice(notice))) => notice.clone(),
                            Ok((_, SeatMessageResult::Held)) => format!(
                                "Routine request queued for the project lead in {project_name}."
                            ),
                            Err(reason) => {
                                format!("Routine request was not sent to {project_name}: {reason}")
                            }
                        });
                        cx.notify();
                        return;
                    }
                    let Some(draft) = this.drafts.get_mut(&project) else {
                        return;
                    };
                    match result {
                        Ok((_, SeatMessageResult::Started(run))) => {
                            draft.ask.clear();
                            draft.command_instruction = None;
                            draft.routine_intent = false;
                            this.editor.update(cx, |editor, cx| {
                                editor.set_value(String::new(), window, cx);
                            });
                            this.status.started_work = Some(started_work(project_name, run, None));
                            this.close(window, cx);
                        }
                        Ok((_, SeatMessageResult::Compacted)) => {
                            this.status.error = Some(format!(
                                "Project lead context was compacted in {project_name}; your routine request was not sent. Review the draft and try again."
                            ));
                            this.submit_attempted = true;
                        }
                        Ok((_, SeatMessageResult::LocalNotice(notice))) => {
                            this.status.routine_notice = Some(notice);
                        }
                        Ok((owner, SeatMessageResult::Held)) => {
                            draft.ask.clear();
                            draft.command_instruction = None;
                            draft.routine_intent = false;
                            this.editor.update(cx, |editor, cx| {
                                editor.set_value(String::new(), window, cx);
                            });
                            this.status.queued_routine = Some(QueuedRoutineIntent {
                                project,
                                owner,
                                project_name,
                            });
                            this.close(window, cx);
                        }
                        Err(reason) => {
                            this.status.error = Some(reason);
                            this.submit_attempted = true;
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    fn load_prompt_command(&mut self, project: ProjectId, ask: String, cx: &mut Context<Self>) {
        self.status.submitting = true;
        self.status.progress = Some("Loading command…".to_owned());
        self.status.error = None;
        let data = self
            .data
            .for_project(project, self.data.project_name().to_owned());
        cx.spawn(async move |this, cx| {
            let result = data.expand_prompt_command(&ask).await;
            let _ = this.update(cx, |this, cx| {
                this.status.submitting = false;
                this.status.progress = None;
                if !this.open || this.status.selected_project != Some(project) {
                    return;
                }
                let Some(draft) = this.drafts.get_mut(&project) else {
                    return;
                };
                if draft.ask != ask {
                    return;
                }
                match result {
                    Ok(expanded) => {
                        draft.command_instruction = Some(expanded.instruction_layer);
                        this.begin_submit(cx);
                    }
                    Err(reason) => {
                        this.status.error = Some(reason);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn submit(
        &mut self,
        plan: crate::shell::runtime_data::WorkStartPlan,
        cx: &mut Context<Self>,
    ) {
        self.status.pending = Some(plan.clone());
        self.status.submitting = true;
        self.status.error = None;
        let creating_seat = plan.explicit_seat.is_none()
            && self.status.roster_authority == RosterAuthority::Authoritative
            && self.status.seats.is_empty()
            && !self.status.seat_ready_for_pending;
        self.status.progress = Some(if creating_seat {
            "Creating a seat for this task…".to_owned()
        } else {
            "Starting…".to_owned()
        });
        let data = self.data.for_project(
            plan.create.scope.project(),
            self.data.project_name().to_owned(),
        );
        let task = plan.create.task;
        let project = plan.create.scope.project();
        let project_name = self
            .status
            .projects
            .iter()
            .find(|item| item.id == project)
            .map_or_else(
                || self.data.project_name().to_owned(),
                |item| item.name.clone(),
            );
        let (seat_ready_tx, seat_ready_rx) = tokio::sync::oneshot::channel();
        let window_handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let mut start = Box::pin(data.start_work_with_outcome(plan, Some(seat_ready_tx)));
            let result_before_progress = tokio::select! {
                result = &mut start => Some(result),
                ready = seat_ready_rx => {
                    if ready.is_ok() {
                        let _ = this.update(cx, |this, cx| {
                            this.status.seat_ready_for_pending = true;
                            this.status.progress = Some("Starting…".to_owned());
                            cx.notify();
                        });
                    }
                    None
                }
            };
            let result = match result_before_progress {
                Some(result) => result,
                None => start.await,
            };
            let _ = cx.update_window(window_handle, |_, window, app| {
                let _ = this.update(app, |this, cx| {
                    this.complete_start(result, project, task, project_name, window, cx);
                });
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn complete_start(
        &mut self,
        result: Result<WorkStartOutcome, super::super::WorkStartError>,
        project: ProjectId,
        task: TaskId,
        project_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.status.submitting = false;
        self.status.progress = None;
        match result {
            Ok(WorkStartOutcome::Started(run)) if run.task == task => {
                let authored_message =
                    authored_message_for_started_task(self.status.pending.as_ref(), task);
                self.status.pending = None;
                self.status.seat_ready_for_pending = false;
                self.status.started_work = Some(started_work(project_name, run, authored_message));
                self.close(window, cx);
            }
            Ok(WorkStartOutcome::Queued {
                project: queued_project,
                owner,
            }) if queued_project == project => {
                self.status.pending = None;
                self.status.seat_ready_for_pending = false;
                self.status.queued_work = Some(QueuedWork {
                    project,
                    owner,
                    project_name,
                });
                self.close(window, cx);
            }
            Err(error) => {
                error.report(project);
                self.status.error = Some(error.to_string());
            }
            Ok(WorkStartOutcome::Started(_) | WorkStartOutcome::Queued { .. }) => {
                self.status.error = Some(
                    "The work result did not match this request. Reload the project.".to_owned(),
                );
            }
        }
        cx.notify();
    }

    pub(crate) fn schedule_from_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.schedule(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepted_routine_clears_only_the_exact_submitted_draft() {
        let mut submitted = WorkDraft {
            ask: "Review support tickets monthly".to_owned(),
            routine_intent: true,
            command_instruction: Some("internal layer".to_owned()),
            ..WorkDraft::default()
        };
        assert!(clear_accepted_routine_draft(
            Some(&mut submitted),
            "Review support tickets monthly"
        ));
        assert_eq!(submitted.ask, "");
        assert!(!submitted.routine_intent);
        assert!(submitted.command_instruction.is_none());

        let mut newer = WorkDraft {
            ask: "Review support tickets weekly".to_owned(),
            routine_intent: true,
            ..WorkDraft::default()
        };
        assert!(!clear_accepted_routine_draft(
            Some(&mut newer),
            "Review support tickets monthly"
        ));
        assert_eq!(newer.ask, "Review support tickets weekly");
        assert!(newer.routine_intent);
    }

    #[test]
    fn started_work_keeps_the_matching_authored_user_message() {
        use hull_core::{ContentBlock, Message, MessageId, Role};

        let task = TaskId::new();
        let message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Write the requested file".to_owned(),
            }],
        );
        let plan = crate::shell::runtime_data::WorkStartPlan {
            create: hull_runtime::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: hull_core::Scope::new(ProjectId::new(), None, None)
                    .expect("valid project scope"),
                title: "Write the requested file".to_owned(),
                outcome: "Write the requested file".to_owned(),
                done_condition: "Complete the request".to_owned(),
                first_obligation: hull_core::QueueItemId::new(),
                owner: SeatId::new(),
                source_revision: None,
            },
            seat_request_id: CommandId::new(),
            explicit_seat: None,
            authored_message: message.clone(),
            pin_command: CommandId::new(),
            run: hull_core::RunId::new(),
            attempt: hull_core::AttemptId::new(),
            generate_command: CommandId::new(),
        };

        assert_eq!(
            authored_message_for_started_task(Some(&plan), task),
            Some(message)
        );
        assert!(authored_message_for_started_task(Some(&plan), TaskId::new()).is_none());
    }

    #[test]
    fn compacting_project_lead_preserves_unsent_routine_draft() {
        let submitted_ask = "Review support tickets monthly";
        let mut draft = WorkDraft {
            ask: submitted_ask.to_owned(),
            routine_intent: true,
            command_instruction: Some("internal layer".to_owned()),
            ..WorkDraft::default()
        };
        let result = Ok((SeatId::new(), SeatMessageResult::Compacted));

        assert!(!clear_routine_draft_after_result(
            Some(&mut draft),
            submitted_ask,
            &result
        ));
        assert_eq!(draft.ask, submitted_ask);
        assert!(draft.routine_intent);
        assert_eq!(draft.command_instruction.as_deref(), Some("internal layer"));
    }

    #[test]
    fn failed_routine_send_preserves_the_draft_and_intent_toggle() {
        let submitted_ask = "Review support tickets every weekday";
        let mut draft = WorkDraft {
            ask: submitted_ask.to_owned(),
            routine_intent: true,
            command_instruction: Some("internal layer".to_owned()),
            ..WorkDraft::default()
        };
        let result: Result<(SeatId, SeatMessageResult), String> =
            Err("the project lead provider is unavailable".to_owned());

        assert!(!clear_routine_draft_after_result(
            Some(&mut draft),
            submitted_ask,
            &result
        ));
        assert_eq!(draft.ask, submitted_ask);
        assert!(draft.routine_intent);
        assert_eq!(draft.command_instruction.as_deref(), Some("internal layer"));
    }
}
