//! New Work composer: durable, project-scoped ad-hoc work entry.
use std::collections::BTreeMap;

use std::rc::Rc;

use gpui::{Context, Entity, Focusable, Render, Subscription, Window, div, prelude::*, px};
use gpui_component::input::{InputEvent, TextareaState};
use hull_core::{
    AttemptId, CommandId, ContentBlock, Message, MessageId, ProjectId, QueueItemId, Role, RunId,
    Scope, SeatId, SeatViewSnapshot, TaskId, ViewAvailability,
};
use hull_runtime::eligible_seat_ids;
use hull_store::{CreateWorkInput, ProjectListItem};

use crate::{
    composer_pill::{ComposerPill, ComposerPillHandlers, ComposerPillProps},
    shell::{
        AppShell,
        runtime_data::{RuntimeProjectData, StartedRun, WorkStartPlan},
    },
    theme::Theme,
};

const PROJECT_PAGE_SIZE: usize = 500;
const MAX_TITLE_CHARS: usize = 96;

pub(crate) fn sample_voice_preview_enabled() -> bool {
    sample_voice_preview_enabled_for(
        cfg!(debug_assertions),
        std::env::var("HULL_VOICE_PREVIEW").ok().as_deref(),
    )
}

fn sample_voice_preview_enabled_for(debug_build: bool, override_value: Option<&str>) -> bool {
    debug_build || override_value == Some("1")
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct WorkDraft {
    pub project: Option<ProjectId>,
    pub ask: String,
    pub seat: Option<SeatId>,
}

impl WorkDraft {
    pub fn validation_reason(
        &self,
        projects_loaded: bool,
        has_project: bool,
    ) -> Option<&'static str> {
        if !projects_loaded {
            return Some("Loading projects");
        }
        if !has_project || self.project.is_none() {
            return Some("Choose a project to continue");
        }
        if self.ask.trim().is_empty() {
            return Some("Add a short description of the work");
        }
        None
    }

    fn visible_validation_reason(
        &self,
        projects_loaded: bool,
        has_project: bool,
        submit_attempted: bool,
    ) -> Option<&'static str> {
        submit_attempted
            .then(|| self.validation_reason(projects_loaded, has_project))
            .flatten()
    }
}

pub(crate) fn available_seat_ids(project: ProjectId, seats: &[hull_core::SeatView]) -> Vec<SeatId> {
    eligible_seat_ids(&SeatViewSnapshot {
        project,
        cursor: hull_core::EventCursor::new(0),
        observed_at: hull_core::Timestamp::now(),
        availability: ViewAvailability::Available(()),
        seats: seats.to_vec(),
    })
}

fn roster_seat_ids(
    project: ProjectId,
    seats: &[hull_core::SeatView],
    authoritative: bool,
) -> Vec<SeatId> {
    if authoritative {
        available_seat_ids(project, seats)
    } else {
        Vec::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StartSeatError {
    Unavailable,
    NoAvailableSeat,
}

fn start_owner(
    requested: Option<SeatId>,
    eligible: &[SeatId],
    authoritative_empty: bool,
) -> Result<(SeatId, Option<SeatId>), StartSeatError> {
    if let Some(seat) = requested {
        return eligible
            .contains(&seat)
            .then_some((seat, Some(seat)))
            .ok_or(StartSeatError::Unavailable);
    }
    if let Some(seat) = eligible.first().copied() {
        return Ok((seat, None));
    }
    if authoritative_empty {
        return Ok((SeatId::new(), None));
    }
    Err(StartSeatError::NoAvailableSeat)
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

pub(crate) fn work_input(draft: &WorkDraft, owner: SeatId) -> Option<CreateWorkInput> {
    let project = draft.project?;
    let ask = draft.ask.trim();
    if ask.is_empty() {
        return None;
    }
    Some(CreateWorkInput {
        command_id: CommandId::new(),
        task: TaskId::new(),
        scope: Scope::new(project, None, None).ok()?,
        title: task_title(ask),
        outcome: ask.to_owned(),
        done_condition: "The requested work is complete and verified.".to_owned(),
        first_obligation: QueueItemId::new(),
        owner,
        source_revision: None,
    })
}

fn work_start_plan(draft: &WorkDraft, owner: SeatId) -> Option<WorkStartPlan> {
    let create = work_input(draft, owner)?;
    Some(WorkStartPlan {
        create,
        authored_message: Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: draft.ask.trim().to_owned(),
            }],
        ),
        pin_command: CommandId::new(),
        run: RunId::new(),
        attempt: AttemptId::new(),
        generate_command: CommandId::new(),
    })
}

fn task_title(ask: &str) -> String {
    let first_line = ask.lines().next().unwrap_or(ask).trim();
    let mut title = first_line.chars().take(MAX_TITLE_CHARS).collect::<String>();
    if ask.lines().count() > 1 || first_line.chars().count() > MAX_TITLE_CHARS {
        title.push('…');
    }
    title
}

fn is_submit_press_enter(event: &InputEvent) -> bool {
    matches!(
        event,
        InputEvent::PressEnter {
            secondary: true,
            ..
        }
    )
}

fn is_sample_voice_shortcut(platform_modifier: bool, shift: bool, key: &str) -> bool {
    sample_voice_preview_enabled() && platform_modifier && shift && key.eq_ignore_ascii_case("v")
}

pub(crate) struct StartedWork {
    pub project_name: String,
    pub run: StartedRun,
}

#[derive(Default)]
struct ComposerStatus {
    projects: Vec<ProjectListItem>,
    selected_project: Option<ProjectId>,
    seat_selection: Option<crate::shell::runtime_data::ProjectSelection>,
    seats: Vec<hull_core::SeatView>,
    seats_authoritative: bool,
    projects_loaded: bool,
    seats_loaded: bool,
    error: Option<String>,
    pending: Option<WorkStartPlan>,
    started_work: Option<StartedWork>,
    submitting: bool,
}

struct ComposerPresentation {
    project_name: String,
    seat_label: String,
    model_label: String,
    error: Option<String>,
    send_disabled_reason: Option<String>,
}

fn visible_error_after_attempt(
    attempted: bool,
    status_error: Option<String>,
    validation: Option<&str>,
    fallback: Option<String>,
) -> Option<String> {
    if !attempted {
        return None;
    }
    status_error
        .or_else(|| validation.map(str::to_owned))
        .or(fallback)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum SampleVoiceState {
    #[default]
    Idle,
    Preparing,
    Draft,
}

pub(crate) struct NewWorkComposer {
    data: RuntimeProjectData,
    shell: gpui::WeakEntity<AppShell>,
    editor: Entity<TextareaState>,
    _editor_subscription: Subscription,
    status: ComposerStatus,
    open: bool,
    submit_attempted: bool,
    drafts: BTreeMap<ProjectId, WorkDraft>,
    requested_seat: Option<SeatId>,
    sample_voice: SampleVoiceState,
    sample_voice_previous_text: Option<String>,
}

impl NewWorkComposer {
    fn presentation(&self) -> ComposerPresentation {
        let project = self
            .status
            .projects
            .iter()
            .find(|item| Some(item.id) == self.status.selected_project);
        let project_name = project.map_or_else(
            || {
                if self.status.selected_project.is_some() {
                    self.data.project_name().to_owned()
                } else {
                    "Choose project".to_owned()
                }
            },
            |item| item.name.clone(),
        );
        let draft = self
            .status
            .selected_project
            .and_then(|project| self.drafts.get(&project))
            .cloned()
            .unwrap_or_default();
        let has_project = self.status.selected_project.is_some();
        let visible_validation = draft.visible_validation_reason(
            self.status.projects_loaded,
            has_project,
            self.submit_attempted,
        );
        let available_seats = self
            .status
            .selected_project
            .map_or_else(Vec::new, |project| {
                roster_seat_ids(project, &self.status.seats, self.status.seats_authoritative)
            });
        let auto_owner = available_seats.first().copied();
        let selected_owner = draft
            .seat
            .filter(|selected| available_seats.contains(selected));
        let default_route = self.data.default_route_presentation();
        let seat_label = draft
            .seat
            .and_then(|seat| self.status.seats.iter().find(|item| item.seat == seat))
            .map_or_else(|| "Auto".to_owned(), |seat| seat.display_name.clone());
        let model_label = default_route
            .model
            .clone()
            .or_else(|| {
                selected_owner
                    .or(auto_owner)
                    .and_then(|owner| self.status.seats.iter().find(|seat| seat.seat == owner))
                    .and_then(|seat| match &seat.route_label {
                        ViewAvailability::Available(Some(label)) if !label.trim().is_empty() => {
                            Some(label.clone())
                        }
                        _ => None,
                    })
            })
            .unwrap_or_else(|| "Model unavailable".to_owned());
        let send_disabled_reason = if !self.status.seats_loaded {
            Some("Available seats are still loading.".to_owned())
        } else {
            default_route.disabled_reason
        };
        let fallback = (self.status.seats_loaded && available_seats.is_empty())
            .then(|| {
                if self.status.seats_authoritative {
                    "No available seat. Choose a seat or try again later.".to_owned()
                } else {
                    "Seat availability could not be confirmed. Refresh the project and try again."
                        .to_owned()
                }
            })
            .or_else(|| {
                (draft.seat.is_some() && selected_owner.is_none())
                    .then(|| "That seat is unavailable. Choose Auto or another seat.".to_owned())
            });
        let error = visible_error_after_attempt(
            self.submit_attempted,
            self.status.error.clone(),
            visible_validation,
            fallback,
        );

        ComposerPresentation {
            project_name,
            seat_label,
            model_label,
            error,
            send_disabled_reason,
        }
    }

    pub(crate) fn new(
        data: RuntimeProjectData,
        shell: gpui::WeakEntity<AppShell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder("Describe the work…"));
        let subscription = cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
            if is_submit_press_enter(event) {
                this.begin_submit(cx);
            } else if matches!(event, InputEvent::Change) {
                if let Some(project) = this.status.selected_project {
                    let draft = this.drafts.entry(project).or_insert_with(|| WorkDraft {
                        project: Some(project),
                        ..WorkDraft::default()
                    });
                    draft.ask = editor.read(cx).value().to_string();
                }
                this.status.pending = None;
                this.status.error = None;
                this.submit_attempted = false;
                cx.notify();
            }
        });
        let mut composer = Self {
            data,
            shell,
            editor,
            _editor_subscription: subscription,
            status: ComposerStatus::default(),
            open: false,
            submit_attempted: false,
            drafts: BTreeMap::new(),
            requested_seat: None,
            sample_voice: SampleVoiceState::Idle,
            sample_voice_previous_text: None,
        };
        composer.select_project(
            composer.data.project(),
            composer.data.project_name().to_owned(),
            window,
            cx,
        );
        composer.load_projects(cx);
        composer
    }

    pub(crate) fn open_for_project(
        &mut self,
        project: ProjectId,
        project_name: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_name = project_name.into();
        self.select_project(project, project_name, window, cx);
        self.open = true;
        self.submit_attempted = false;
        self.editor.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(crate) fn open_for_seat(
        &mut self,
        project: ProjectId,
        project_name: impl Into<String>,
        seat: SeatId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.requested_seat = Some(seat);
        self.open_for_project(project, project_name, window, cx);
    }

    pub(crate) fn close(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.status.error = None;
        cx.notify();
    }

    pub(crate) fn take_started_work(&mut self) -> Option<StartedWork> {
        self.status.started_work.take()
    }

    fn schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.status.selected_project else {
            self.show_schedule_error("Choose a project before scheduling work.", cx);
            return;
        };
        let instruction = self.editor.read(cx).value().to_string();
        if instruction.trim().is_empty() {
            self.show_schedule_error("Describe the work before scheduling it.", cx);
            return;
        }
        if !self.status.seats_loaded {
            self.show_schedule_error("Wait for available seats to finish loading.", cx);
            return;
        }

        let eligible =
            roster_seat_ids(project, &self.status.seats, self.status.seats_authoritative);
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
                let message = if !self.status.seats_authoritative {
                    "Seat availability could not be confirmed. Refresh the project and try again."
                } else {
                    "No available seat. Add an idle seat before scheduling work."
                };
                self.show_schedule_error(message, cx);
                return;
            }
        };

        let opened = self.shell.update(cx, |shell, cx| {
            shell.open_new_routine_for_project(project, Some(target), instruction, window, cx)
        });
        match opened {
            Ok(true) => {
                self.open = false;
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

    fn select_project(
        &mut self,
        project: ProjectId,
        project_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.status.selected_project = Some(project);
        let draft = self.drafts.entry(project).or_insert_with(|| WorkDraft {
            project: Some(project),
            ..WorkDraft::default()
        });
        self.editor.update(cx, |editor, cx| {
            editor.set_value(draft.ask.clone(), window, cx);
        });
        self.status.seats.clear();
        self.status.seats_authoritative = false;
        self.status.seats_loaded = false;
        self.sample_voice = SampleVoiceState::Idle;
        self.sample_voice_previous_text = None;
        self.status.error = None;
        self.status.pending = None;
        self.submit_attempted = false;
        let data = self.data.for_project(project, project_name);
        let selection =
            crate::shell::runtime_data::ProjectSelection::new(project, CommandId::new());
        self.status.seat_selection = Some(selection);
        self.status.submitting = false;
        self.status.selected_project = Some(project);
        Self::load_project_seats(data, selection, cx);
    }

    fn load_projects(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let outcome = data.load_projects(0, PROJECT_PAGE_SIZE).await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(page) = outcome.result {
                    this.status.projects = page
                        .projects
                        .into_iter()
                        .filter(|project| project.archived_at.is_none())
                        .collect();
                    this.status.projects_loaded = true;
                } else {
                    this.status.error = Some(
                        "Projects could not be loaded. Reopen the composer to retry.".to_owned(),
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_project_seats(
        data: RuntimeProjectData,
        selection: crate::shell::runtime_data::ProjectSelection,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let outcome = data.load_project(selection).await;
            let _ = this.update(cx, |this, cx| {
                if this.status.seat_selection != Some(selection) {
                    return;
                }
                match outcome.result {
                    Ok(snapshot) => {
                        this.status.seats_authoritative =
                            matches!(snapshot.availability, ViewAvailability::Available(()));
                        this.status.seats = snapshot.seats;
                        this.status.seats_loaded = true;
                        if let Some(requested) = this.requested_seat.take()
                            && roster_seat_ids(
                                selection.project(),
                                &this.status.seats,
                                this.status.seats_authoritative,
                            )
                            .contains(&requested)
                        {
                            let draft =
                                this.drafts.entry(selection.project()).or_insert_with(|| {
                                    WorkDraft {
                                        project: Some(selection.project()),
                                        ..WorkDraft::default()
                                    }
                                });
                            draft.seat = Some(requested);
                        }
                    }
                    Err(_) => {
                        this.status.error = Some(
                            "Project seats could not be loaded. Retry after reconnecting."
                                .to_owned(),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn next_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.status.projects.is_empty() {
            return;
        }
        let current = self.status.selected_project;
        let index = self
            .status
            .projects
            .iter()
            .position(|item| Some(item.id) == current)
            .unwrap_or(0);
        let next = &self.status.projects[(index + 1) % self.status.projects.len()];
        self.select_project(next.id, next.name.clone(), window, cx);
    }

    fn cycle_seat(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.status.selected_project else {
            return;
        };
        let choices = roster_seat_ids(project, &self.status.seats, self.status.seats_authoritative);
        let draft = self.drafts.entry(project).or_insert_with(|| WorkDraft {
            project: Some(project),
            ..WorkDraft::default()
        });
        draft.seat = match draft.seat {
            None => choices.first().copied(),
            Some(current) => choices
                .iter()
                .position(|seat| *seat == current)
                .and_then(|index| choices.get(index + 1).copied()),
        };
        self.status.pending = None;
        self.status.error = None;
        cx.notify();
    }

    fn begin_submit(&mut self, cx: &mut Context<Self>) {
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
        if !self.status.seats_loaded {
            self.status.error =
                Some("Available seats are still loading. Try again shortly.".into());
            cx.notify();
            return;
        }
        let plan = if let Some(plan) = self.status.pending.clone() {
            plan
        } else {
            let available_seats =
                roster_seat_ids(project, &self.status.seats, self.status.seats_authoritative);
            let authoritative_empty = self.status.seats_authoritative
                && self.status.seats.is_empty()
                && draft.seat.is_none();
            let (owner, _explicit_seat) =
                match start_owner(draft.seat, &available_seats, authoritative_empty) {
                    Ok(selection) => selection,
                    Err(StartSeatError::Unavailable) => {
                        self.status.error = Some(
                            "That seat is no longer available. Choose Auto or another seat.".into(),
                        );
                        cx.notify();
                        return;
                    }
                    Err(StartSeatError::NoAvailableSeat) => {
                        self.status.error =
                            Some("No available seat. Choose a seat or try again later.".to_owned());
                        cx.notify();
                        return;
                    }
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

    fn submit(&mut self, plan: WorkStartPlan, cx: &mut Context<Self>) {
        self.status.pending = Some(plan.clone());
        self.status.submitting = true;
        self.status.error = None;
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
        cx.spawn(async move |this, cx| {
            let result = data.start_work(plan).await;
            let _ = this.update(cx, |this, cx| {
                this.status.submitting = false;
                match result {
                    Ok(run) if run.task == task => {
                        this.status.pending = None;
                        this.status.started_work = Some(StartedWork { project_name, run });
                        this.open = false;
                    }
                    Err(error) => {
                        this.status.error = Some(error);
                    }
                    Ok(_) => {
                        this.status.error = Some(
                            "The run started for a different work item. Reload the project."
                                .to_owned(),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if key.eq_ignore_ascii_case("escape") {
            self.close(window, cx);
            window.prevent_default();
        } else if key.eq_ignore_ascii_case("tab") {
            if event.keystroke.modifiers.shift {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            window.prevent_default();
        } else if is_sample_voice_shortcut(
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.shift,
            key,
        ) {
            self.toggle_sample_voice_draft(window.window_handle(), window, cx);
            window.prevent_default();
        }
    }

    fn insert_sample_voice_draft(&mut self, window: gpui::AnyWindowHandle, cx: &mut Context<Self>) {
        if !sample_voice_preview_enabled() {
            return;
        }
        let Some(project) = self.status.selected_project else {
            return;
        };
        if self.sample_voice == SampleVoiceState::Preparing {
            return;
        }
        let previous_text = self.editor.read(cx).value().to_string();
        self.sample_voice = SampleVoiceState::Preparing;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = crate::voice_draft::sample_voice_draft().await;
            let _ = cx.update_window(window, |_, window, app| {
                let _ = this.update(app, |this, app| {
                    if this.status.selected_project != Some(project) {
                        return;
                    }
                    this.sample_voice = SampleVoiceState::Idle;
                    if let Ok(text) = result {
                        this.editor.update(app, |editor, app| {
                            editor.set_value(text, window, app);
                        });
                        this.sample_voice = SampleVoiceState::Draft;
                        this.sample_voice_previous_text = Some(previous_text);
                        this.status.error = None;
                    } else {
                        this.status.error =
                            Some("The sample voice draft could not be prepared.".into());
                        this.submit_attempted = true;
                    }
                    app.notify();
                });
            });
        })
        .detach();
    }

    fn toggle_sample_voice_draft(
        &mut self,
        handle: gpui::AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sample_voice == SampleVoiceState::Draft {
            self.discard_sample_voice_draft(window, cx);
        } else {
            self.insert_sample_voice_draft(handle, cx);
        }
    }

    pub(crate) fn preview_sample_voice_from_palette(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.open {
            return;
        }
        self.toggle_sample_voice_draft(window.window_handle(), window, cx);
    }

    fn discard_sample_voice_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sample_voice != SampleVoiceState::Draft {
            return;
        }
        self.sample_voice = SampleVoiceState::Idle;
        let previous_text = self.sample_voice_previous_text.take().unwrap_or_default();
        self.editor.update(cx, |editor, cx| {
            editor.set_value(previous_text, window, cx);
        });
        cx.notify();
    }
}

impl Render for NewWorkComposer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
        let presentation = self.presentation();
        let handlers = ComposerPillHandlers {
            project: Some(Rc::new(
                cx.listener(|this, _, window, cx| this.next_project(window, cx)),
            )),
            seat: Some(Rc::new(cx.listener(|this, _, _, cx| this.cycle_seat(cx)))),
            model: None,
            schedule: Some(Rc::new(
                cx.listener(|this, _, window, cx| this.schedule(window, cx)),
            )),
            send: Some(Rc::new(cx.listener(|this, _, _, cx| this.begin_submit(cx)))),
            retry: Some(Rc::new(cx.listener(|this, _, _, cx| {
                if let Some(input) = this.status.pending.clone() {
                    this.submit(input, cx);
                }
            }))),
            voice_action: (sample_voice_preview_enabled()
                && self.sample_voice != SampleVoiceState::Preparing)
                .then(|| {
                    Rc::new(cx.listener(|this, _, window, cx| {
                        this.toggle_sample_voice_draft(window.window_handle(), window, cx);
                    })) as crate::composer_pill::Listener
                }),
            key_down: Some(Rc::new(cx.listener(|this, event, window, cx| {
                this.handle_key_down(event, window, cx);
            }))),
        };
        let pill = ComposerPill::new(ComposerPillProps {
            id_prefix: "new-work".to_owned(),
            editor: self.editor.clone(),
            project: presentation.project_name,
            seat: presentation.seat_label,
            model: presentation.model_label,
            error: presentation.error,
            send_disabled_reason: presentation.send_disabled_reason,
            sending: self.status.submitting,
            model_picker_enabled: false,
            theme,
        })
        .handlers(handlers)
        .voice_preview(
            sample_voice_preview_enabled(),
            self.sample_voice == SampleVoiceState::Draft,
            (self.sample_voice == SampleVoiceState::Draft)
                .then(|| "Sample only, not speech. Edit or discard before sending.".to_owned()),
        );
        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(56.))
            .bg(theme.overlay_scrim)
            .occlude()
            .child(div().w(px(640.)).flex().flex_col().child(pill))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_voice_preview_is_hidden_in_release_unless_explicitly_enabled() {
        assert!(!sample_voice_preview_enabled_for(false, None));
        assert!(!sample_voice_preview_enabled_for(false, Some("0")));
        assert!(!sample_voice_preview_enabled_for(false, Some("true")));
        assert!(sample_voice_preview_enabled_for(false, Some("1")));
        assert!(sample_voice_preview_enabled_for(true, None));
    }

    #[test]
    fn composer_requires_a_project_and_nonempty_work_description() {
        let mut draft = WorkDraft::default();
        assert_eq!(
            draft.validation_reason(true, false),
            Some("Choose a project to continue")
        );
        draft.project = Some(ProjectId::new());
        assert_eq!(
            draft.validation_reason(true, true),
            Some("Add a short description of the work")
        );
        assert_eq!(draft.visible_validation_reason(true, true, false), None);
        assert_eq!(
            draft.visible_validation_reason(true, true, true),
            Some("Add a short description of the work")
        );
        draft.ask = "Ship the feature".into();
        assert_eq!(draft.validation_reason(true, true), None);
    }

    #[test]
    fn seat_unavailable_message_waits_until_start_is_attempted() {
        let unavailable = Some("No available seat. Choose a seat or try again later.".to_owned());
        assert_eq!(
            visible_error_after_attempt(false, None, None, unavailable.clone()),
            None
        );
        assert_eq!(
            visible_error_after_attempt(true, None, None, unavailable.clone()),
            unavailable
        );
    }

    #[test]
    fn auto_start_creates_a_candidate_only_for_an_authoritative_empty_roster() {
        let (candidate, explicit) = start_owner(None, &[], true).unwrap();
        assert_eq!(explicit, None);
        assert_eq!(
            start_owner(None, &[], false),
            Err(StartSeatError::NoAvailableSeat)
        );
        assert_eq!(
            start_owner(Some(SeatId::new()), &[], true),
            Err(StartSeatError::Unavailable)
        );

        let draft = WorkDraft {
            project: Some(ProjectId::new()),
            ask: "Review the latest feedback".into(),
            seat: None,
        };
        let plan = work_start_plan(&draft, candidate).unwrap();
        let retry = plan.clone();
        assert_eq!(plan.create.owner, candidate);
        assert_eq!(retry.create.owner, candidate);
        assert_eq!(retry.create.command_id, plan.create.command_id);
    }

    #[test]
    fn auto_start_keeps_the_selected_existing_seat_as_auto_policy() {
        let seat = SeatId::new();
        assert_eq!(start_owner(None, &[seat], false), Ok((seat, None)));
        assert_eq!(
            start_owner(Some(seat), &[seat], false),
            Ok((seat, Some(seat)))
        );
        assert!(roster_seat_ids(ProjectId::new(), &[], false).is_empty());
    }

    #[test]
    fn schedule_uses_auto_priority_and_rejects_a_stale_explicit_seat() {
        let first = SeatId::new();
        let second = SeatId::new();
        let eligible = [first, second];

        assert_eq!(resolve_schedule_target(None, &eligible), Ok(first));
        assert_eq!(resolve_schedule_target(Some(second), &eligible), Ok(second));
        assert_eq!(
            resolve_schedule_target(Some(SeatId::new()), &eligible),
            Err(ScheduleTargetError::Unavailable)
        );
        assert_eq!(
            resolve_schedule_target(None, &[]),
            Err(ScheduleTargetError::NoAvailableSeat)
        );
    }

    #[test]
    fn work_input_preserves_plain_text_and_bounds_title() {
        let ask = format!("{}\nsecond line", "a".repeat(120));
        let draft = WorkDraft {
            project: Some(ProjectId::new()),
            ask: ask.clone(),
            seat: None,
        };
        let input = work_input(&draft, SeatId::new()).unwrap();
        assert_eq!(input.outcome, ask);
        assert_eq!(input.title.chars().count(), MAX_TITLE_CHARS + 1);
        assert!(input.title.ends_with('…'));
        assert_eq!(input.scope.mission(), None);
    }

    #[gpui::test]
    fn cmd_enter_submits_while_plain_enter_inserts_a_newline(test_cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext as _, IntoElement, div};
        use gpui_component::input::Textarea;

        struct EnterHarness {
            editor: Entity<TextareaState>,
            submits: usize,
            _subscription: Subscription,
        }

        impl Render for EnterHarness {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(Textarea::new(&self.editor))
            }
        }

        test_cx.update(gpui_kit::init);
        let mut editor_state = None;
        let (harness, window) = test_cx.add_window_view(|window, cx| {
            let editor = cx.new(|cx| TextareaState::new(window, cx).default_value("draft"));
            editor.update(cx, |state, cx| {
                state.set_selected_range(5..5, cx);
                state.focus(window, cx);
            });
            let subscription = cx.subscribe(&editor, |this: &mut EnterHarness, _, event, _| {
                if is_submit_press_enter(event) {
                    this.submits += 1;
                }
            });
            let view = EnterHarness {
                editor: editor.clone(),
                submits: 0,
                _subscription: subscription,
            };
            editor_state = Some(editor);
            view
        });
        let editor = editor_state.expect("test view creates the textarea");

        window.simulate_keystrokes("enter");
        window.read(|cx| assert_eq!(editor.read(cx).value(), "draft\n"));
        window.simulate_keystrokes("secondary-enter");
        window.read(|cx| assert_eq!(harness.read(cx).submits, 1));
    }

    #[test]
    fn cmd_shift_v_is_the_sample_voice_shortcut() {
        assert!(is_sample_voice_shortcut(true, true, "v"));
        assert!(is_sample_voice_shortcut(true, true, "V"));
        assert!(!is_sample_voice_shortcut(true, false, "v"));
        assert!(!is_sample_voice_shortcut(false, true, "v"));
        assert!(!is_sample_voice_shortcut(true, true, "x"));
    }
}
