use gpui::{AppContext, Context, Window};
use hull_core::{CommandId, ProjectId, SeatId, TaskId};

use super::{NewWorkComposer, RosterAuthority, StartedWork, WorkDraft};
use crate::shell::runtime_data::StartedRun;

pub(crate) fn available_seat_ids(project: ProjectId, seats: &[hull_core::SeatView]) -> Vec<SeatId> {
    hull_runtime::eligible_seat_ids(&hull_core::SeatViewSnapshot {
        project,
        cursor: hull_core::EventCursor::new(0),
        observed_at: hull_core::Timestamp::now(),
        availability: hull_core::ViewAvailability::Available(()),
        seats: seats.to_vec(),
    })
}

pub(crate) fn resolve_schedule_target(
    requested: Option<SeatId>,
    eligible: &[SeatId],
) -> Result<SeatId, ScheduleTargetError> {
    match requested {
        Some(seat) if eligible.contains(&seat) => Ok(seat),
        Some(_) => Err(ScheduleTargetError::Unavailable),
        None => eligible
            .first()
            .copied()
            .ok_or(ScheduleTargetError::NoAvailableSeat),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScheduleTargetError {
    NoAvailableSeat,
    Unavailable,
}

pub(super) fn start_owner(
    requested: Option<SeatId>,
    eligible: &[SeatId],
    authoritative_empty: bool,
    candidate: SeatId,
) -> Option<SeatId> {
    match requested {
        Some(selected) => eligible.contains(&selected).then_some(selected),
        None => eligible
            .first()
            .copied()
            .or_else(|| authoritative_empty.then_some(candidate)),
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
    pub(super) fn schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.status.selected_project else {
            self.show_schedule_error("Choose a project before scheduling work.", cx);
            return;
        };
        let instruction = self.editor.read(cx).value().to_string();
        if instruction.trim().is_empty() {
            self.show_schedule_error("Describe the work before scheduling it.", cx);
            return;
        }
        if self.status.roster_authority != RosterAuthority::Authoritative {
            let message = if self.status.roster_authority == RosterAuthority::Loading {
                "Wait for project seats to finish loading."
            } else {
                "Project seats could not be confirmed. Retry after reconnecting."
            };
            self.show_schedule_error(message, cx);
            return;
        }

        let eligible = available_seat_ids(project, &self.status.seats);
        let target = match resolve_schedule_target(
            self.drafts.get(&project).and_then(|draft| draft.seat),
            &eligible,
        ) {
            Ok(target) => target,
            Err(ScheduleTargetError::Unavailable) => {
                self.show_schedule_error(
                    "That seat is unavailable. Choose Auto or another seat.",
                    cx,
                );
                return;
            }
            Err(ScheduleTargetError::NoAvailableSeat) => {
                self.show_schedule_error(
                    "No available seat. Add an idle seat before scheduling work.",
                    cx,
                );
                return;
            }
        };

        let opened = self.shell.update(cx, |shell, cx| {
            shell.open_new_routine_for_project(
                project,
                Some(target),
                instruction,
                &self.schedule_focus,
                window,
                cx,
            )
        });
        match opened {
            Ok(true) => {
                self.close(window, cx);
                self.status.error = None;
                self.submit_attempted = false;
            }
            Ok(false) => self.show_schedule_error(
                "The project or seat changed. Keep this draft and try again.",
                cx,
            ),
            Err(_) => self.show_schedule_error(
                "Couldn't open the routine editor. Keep this draft and try again.",
                cx,
            ),
        }
        cx.notify();
    }

    fn show_schedule_error(&mut self, message: &str, cx: &mut Context<Self>) {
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
        if let Some(reason) = self.data.default_route_presentation().disabled_reason {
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
            let available_seats = available_seat_ids(project, &self.status.seats);
            let authoritative_empty = self.status.roster_authority
                == RosterAuthority::Authoritative
                && self.status.seats.is_empty()
                && draft.seat.is_none();
            let Some(owner) = start_owner(
                draft.seat,
                &available_seats,
                authoritative_empty,
                SeatId::new(),
            ) else {
                self.status.error = Some(if draft.seat.is_some() {
                    "That seat is unavailable. Choose Auto or another seat.".to_owned()
                } else {
                    "No idle seat is available for this project. Try again when a seat is free."
                        .to_owned()
                });
                cx.notify();
                return;
            };
            let Some(plan) = work_start_plan(&draft, owner) else {
                self.status.error = Some("Add an ask and choose Run now.".to_owned());
                cx.notify();
                return;
            };
            plan
        };
        self.submit(plan, cx);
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
            let mut start = Box::pin(data.start_work_with_progress(plan, Some(seat_ready_tx)));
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
        result: Result<StartedRun, super::super::WorkStartError>,
        project: ProjectId,
        task: TaskId,
        project_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.status.submitting = false;
        self.status.progress = None;
        match result {
            Ok(run) if run.task == task => {
                self.status.pending = None;
                self.status.seat_ready_for_pending = false;
                self.status.started_work = Some(StartedWork { project_name, run });
                self.close(window, cx);
            }
            Err(error) => {
                error.report(project);
                self.status.error = Some(error.to_string());
            }
            Ok(_) => {
                self.status.error = Some(
                    "The run started for a different work item. Reload the project.".to_owned(),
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
