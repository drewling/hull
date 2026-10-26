//! New Work composer: durable, project-scoped ad-hoc work entry.
use std::collections::BTreeMap;

use std::rc::Rc;

use gpui::{
    Context, Entity, FocusHandle, Focusable, MouseButton, Render, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::input::{InputEvent, TextareaState};
use hull_core::{
    AttemptId, CommandId, ContentBlock, Message, MessageId, ProjectId, QueueItemId, Role, RunId,
    Scope, SeatId, SeatViewSnapshot, TaskId, ViewAvailability,
};
use hull_runtime::eligible_seat_ids;
use hull_runtime::{CreateWorkInput, ProjectListItem};

use crate::{
    composer_pill::{
        ComposerFocusMode, ComposerPill, ComposerPillFocusHandles, ComposerPillHandlers,
        ComposerPillProps,
    },
    keymap::{self, ActionId, KeymapState},
    shell::{
        AppShell,
        runtime_data::{RuntimeProjectData, StartedRun, WorkStartPlan},
    },
    theme::{COMPOSER_MAX_WIDTH, Theme},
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
    pub command_instruction: Option<String>,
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

fn start_owner(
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

fn matches_start_work_press_enter(secondary: bool, shift: bool, state: &KeymapState) -> bool {
    let Some(chord) = state.chord(ActionId::StartWork) else {
        return false;
    };
    let Ok(keystroke) = gpui::Keystroke::parse(chord) else {
        return false;
    };
    let modifiers = keystroke.modifiers;
    keystroke.key.eq_ignore_ascii_case("enter")
        && modifiers.secondary() == secondary
        && modifiers.shift == shift
        && !modifiers.control
        && !modifiers.alt
        && !modifiers.function
}

fn task_title(ask: &str) -> String {
    let first_line = ask.lines().next().unwrap_or(ask).trim();
    let mut title = first_line.chars().take(MAX_TITLE_CHARS).collect::<String>();
    if ask.lines().count() > 1 || first_line.chars().count() > MAX_TITLE_CHARS {
        title.push('…');
    }
    title
}

#[cfg(test)]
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
    projects_loaded: bool,
    roster_authority: RosterAuthority,
    error: Option<String>,
    pending: Option<WorkStartPlan>,
    started_work: Option<StartedWork>,
    submitting: bool,
    seat_ready_for_pending: bool,
    progress: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum RosterAuthority {
    #[default]
    Loading,
    Unknown,
    Authoritative,
}

struct ComposerPresentation {
    project_name: String,
    seat_label: String,
    model_label: String,
    error: Option<String>,
    send_disabled_reason: Option<String>,
    progress: Option<String>,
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
    window_handle: gpui::AnyWindowHandle,
    schedule_focus: FocusHandle,
    focus_handles: ComposerPillFocusHandles,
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
    fn error_message(
        &self,
        draft: &WorkDraft,
        visible_validation: Option<&str>,
        available_seats: &[SeatId],
        selected_owner: Option<SeatId>,
    ) -> Option<String> {
        self.submit_attempted
            .then(|| {
                self.status
                    .error
                    .clone()
                    .or_else(|| visible_validation.map(str::to_owned))
                    .or_else(|| {
                        (self.status.roster_authority == RosterAuthority::Authoritative
                        && available_seats.is_empty()
                        && !self.status.seats.is_empty())
                    .then(|| {
                        "No idle seat is available for this project. Try again when a seat is free."
                            .to_owned()
                    })
                    })
                    .or_else(|| {
                        (draft.seat.is_some() && selected_owner.is_none()).then(|| {
                            "That seat is unavailable. Choose Auto or another seat.".to_owned()
                        })
                    })
            })
            .flatten()
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn focus_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(crate) fn restore_schedule_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        let focus = self.schedule_focus.clone();
        cx.on_next_frame(window, move |_, window, cx| focus.focus(window, cx));
        cx.notify();
    }

    pub(crate) fn palette_start_reason(&self) -> Option<&'static str> {
        if !self.open {
            return Some("Open New work first");
        }
        if self.status.submitting {
            return Some("Work is already starting");
        }
        let Some(project) = self.status.selected_project else {
            return Some("Choose a project to continue");
        };
        let Some(draft) = self.drafts.get(&project) else {
            return Some("Add a short description of the work");
        };
        draft
            .validation_reason(self.status.projects_loaded, true)
            .or_else(|| {
                (self.status.roster_authority == RosterAuthority::Loading)
                    .then_some("Loading available seats")
            })
            .or_else(|| {
                (self.status.roster_authority != RosterAuthority::Authoritative)
                    .then_some("Project seats could not be confirmed")
            })
            .or_else(|| {
                self.data
                    .default_route_presentation()
                    .disabled_reason
                    .as_ref()
                    .map(|_| "Check provider sign-in and route settings")
            })
            .or_else(|| {
                let available = available_seat_ids(project, &self.status.seats);
                let explicit_seat_unavailable =
                    draft.seat.is_some_and(|seat| !available.contains(&seat));
                explicit_seat_unavailable.then_some("Choose Auto or an available seat")
            })
            .or_else(|| {
                (self.status.roster_authority == RosterAuthority::Authoritative
                    && !self.status.seats.is_empty()
                    && available_seat_ids(project, &self.status.seats).is_empty())
                .then_some("No idle seat is available for this project")
            })
    }

    pub(crate) fn start_from_palette(&mut self, cx: &mut Context<Self>) {
        self.begin_submit(cx);
    }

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
                available_seat_ids(project, &self.status.seats)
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
        let send_disabled_reason = if self.status.roster_authority == RosterAuthority::Loading {
            Some("Available seats are still loading.".to_owned())
        } else if self.status.roster_authority != RosterAuthority::Authoritative {
            Some("Project seats could not be confirmed. Retry after reconnecting.".to_owned())
        } else if let Some(reason) = default_route.disabled_reason.clone() {
            Some(reason)
        } else if draft.seat.is_some() && selected_owner.is_none() {
            Some("That seat is unavailable. Choose Auto or another seat.".to_owned())
        } else if available_seats.is_empty() && !self.status.seats.is_empty() {
            Some("No idle seat is available for this project.".to_owned())
        } else if draft.ask.trim().is_empty() {
            Some("Write a task to start.".to_owned())
        } else {
            None
        };
        let error =
            self.error_message(&draft, visible_validation, &available_seats, selected_owner);

        ComposerPresentation {
            project_name,
            seat_label,
            model_label,
            error,
            send_disabled_reason,
            progress: self.status.progress.clone(),
        }
    }

    pub(crate) fn new(
        data: RuntimeProjectData,
        shell: gpui::WeakEntity<AppShell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(data, shell, window, cx, true)
    }

    #[cfg(test)]
    pub(crate) fn new_closed_for_test(
        data: RuntimeProjectData,
        shell: gpui::WeakEntity<AppShell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(data, shell, window, cx, false)
    }

    fn build(
        data: RuntimeProjectData,
        shell: gpui::WeakEntity<AppShell>,
        window: &mut Window,
        cx: &mut Context<Self>,
        load_projects: bool,
    ) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder("Describe the work…"));
        let subscription = cx.subscribe(
            &editor,
            |this, editor, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { secondary, shift } => {
                    if cx.try_global::<KeymapState>().is_some_and(|state| {
                        matches_start_work_press_enter(*secondary, *shift, state)
                    }) {
                        this.begin_submit(cx);
                    }
                }
                InputEvent::Change => {
                    if let Some(project) = this.status.selected_project {
                        let draft = this.drafts.entry(project).or_insert_with(|| WorkDraft {
                            project: Some(project),
                            ..WorkDraft::default()
                        });
                        draft.ask = editor.read(cx).value().to_string();
                        draft.command_instruction = None;
                    }
                    this.status.pending = None;
                    this.status.error = None;
                    this.status.seat_ready_for_pending = false;
                    this.status.progress = None;
                    this.submit_attempted = false;
                    cx.notify();
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        let mut composer = Self {
            data,
            shell,
            editor,
            window_handle: window.window_handle(),
            schedule_focus: cx.focus_handle(),
            focus_handles: ComposerPillFocusHandles {
                project: cx.focus_handle(),
                seat: cx.focus_handle(),
                voice: cx.focus_handle(),
                send: cx.focus_handle(),
            },
            _editor_subscription: subscription,
            status: ComposerStatus::default(),
            open: false,
            submit_attempted: false,
            drafts: BTreeMap::new(),
            requested_seat: None,
            sample_voice: SampleVoiceState::Idle,
            sample_voice_previous_text: None,
        };
        if load_projects {
            composer.select_project(
                composer.data.project(),
                composer.data.project_name().to_owned(),
                window,
                cx,
            );
            composer.load_projects(cx);
        }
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

    pub(crate) fn open_for_prompt_command(
        &mut self,
        project: ProjectId,
        project_name: impl Into<String>,
        command_name: &str,
        arguments: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_for_project(project, project_name, window, cx);
        let Some(draft) = self.drafts.get_mut(&project) else {
            return;
        };
        let command_text = format!("/{command_name} {arguments}");
        draft.ask.clone_from(&command_text);
        draft.command_instruction = None;
        self.editor.update(cx, |editor, cx| {
            editor.set_value(command_text, window, cx);
        });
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

    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.status.error = None;
        let _ = self.shell.update(cx, |shell, cx| {
            shell.restore_focus_after_new_work(window, cx);
        });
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
        self.status.roster_authority = RosterAuthority::Loading;
        self.sample_voice = SampleVoiceState::Idle;
        self.sample_voice_previous_text = None;
        self.status.error = None;
        self.status.pending = None;
        self.status.seat_ready_for_pending = false;
        self.status.progress = None;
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
                if let Ok(snapshot) = outcome.result {
                    this.status.roster_authority =
                        if matches!(snapshot.availability, ViewAvailability::Available(())) {
                            RosterAuthority::Authoritative
                        } else {
                            RosterAuthority::Unknown
                        };
                    this.status.seats = snapshot.seats;
                    if this.status.roster_authority == RosterAuthority::Authoritative
                        && let Some(requested) = this.requested_seat.take()
                        && available_seat_ids(selection.project(), &this.status.seats)
                            .contains(&requested)
                    {
                        let draft =
                            this.drafts
                                .entry(selection.project())
                                .or_insert_with(|| WorkDraft {
                                    project: Some(selection.project()),
                                    ..WorkDraft::default()
                                });
                        draft.seat = Some(requested);
                    }
                } else {
                    this.status.roster_authority = RosterAuthority::Unknown;
                    this.status.error = Some(
                        "Project seats could not be loaded. Retry after reconnecting.".to_owned(),
                    );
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
        let choices = available_seat_ids(project, &self.status.seats);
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
        self.status.seat_ready_for_pending = false;
        self.status.progress = None;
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

    fn submit(&mut self, plan: WorkStartPlan, cx: &mut Context<Self>) {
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
                    this.complete_start(result, task, project_name, window, cx);
                });
            });
        })
        .detach();
        cx.notify();
    }

    fn complete_start(
        &mut self,
        result: Result<StartedRun, String>,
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
            Err(error) => self.status.error = Some(error),
            Ok(_) => {
                self.status.error = Some(
                    "The run started for a different work item. Reload the project.".to_owned(),
                );
            }
        }
        cx.notify();
    }

    fn handle_start_work_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matched = cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::StartWork, state));
        if matched {
            if !event.is_held {
                self.begin_submit(cx);
            }
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    fn handle_capture_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let starts_work = cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::StartWork, state));
        if starts_work {
            self.handle_start_work_key_down(event, window, cx);
            return;
        }

        let key = event.keystroke.key.as_str();
        if key.eq_ignore_ascii_case("escape") {
            self.close(window, cx);
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    fn handle_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.is_held
            && cx.try_global::<KeymapState>().is_some_and(|state| {
                sample_voice_preview_enabled()
                    && keymap::matches_state(event, ActionId::PreviewSampleVoiceDraft, state)
            })
        {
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

    fn render_handlers(&mut self, cx: &mut Context<Self>) -> ComposerPillHandlers {
        ComposerPillHandlers {
            project: Some(Rc::new(
                cx.listener(|this, _, window, cx| this.next_project(window, cx)),
            )),
            seat: Some(Rc::new(cx.listener(|this, _, _, cx| this.cycle_seat(cx)))),
            model: None,
            schedule: Some(Rc::new(
                cx.listener(|this, _, window, cx| this.schedule(window, cx)),
            )),
            schedule_key: Some(Rc::new(cx.listener(
                |this, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.schedule(window, cx);
                    }
                },
            ))),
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
            capture_key_down: Some(Rc::new(cx.listener(|this, event, window, cx| {
                this.handle_capture_key_down(event, window, cx);
            }))),
            key_down: Some(Rc::new(cx.listener(|this, event, window, cx| {
                this.handle_key_down(event, window, cx);
            }))),
        }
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

impl NewWorkComposer {
    pub(crate) fn schedule_from_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.schedule(window, cx);
        }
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
        let handlers = self.render_handlers(cx);
        let pill = ComposerPill::new(ComposerPillProps {
            id_prefix: "new-work".to_owned(),
            editor: self.editor.clone(),
            input_label: "Describe the work".to_owned(),
            send_label: "Send work".to_owned(),
            empty_send_label: "Send work unavailable: Write a task to start".to_owned(),
            project: presentation.project_name,
            max_width: COMPOSER_MAX_WIDTH,
            show_schedule: true,
            seat: presentation.seat_label,
            model: presentation.model_label,
            error: presentation.error,
            send_disabled_reason: presentation.send_disabled_reason,
            progress: presentation.progress,
            sending: self.status.submitting,
            model_picker_enabled: false,
            theme,
            schedule_focus: self.schedule_focus.clone(),
            focus_handles: self.focus_handles.clone(),
            focus_mode: ComposerFocusMode::Modal,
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
            .items_center()
            .justify_center()
            .bg(theme.overlay_scrim)
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close(window, cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .w(px(640.))
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx: &mut gpui::App| {
                        cx.stop_propagation();
                    })
                    .child(pill),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ComposerCloseHarness {
        shell: Entity<AppShell>,
        composer: Entity<NewWorkComposer>,
    }

    impl Render for ComposerCloseHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(self.shell.clone())
                .child(self.composer.clone())
        }
    }

    fn close_test_data() -> (
        tempfile::TempDir,
        tokio::runtime::Runtime,
        RuntimeProjectData,
    ) {
        let root = tempfile::tempdir().expect("test data directory");
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test runtime executor");
        let runtime = hull_runtime::Runtime::new(
            hull_runtime::Store::open(root.path().join("hull.sqlite")).expect("test store"),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .expect("test runtime");
        let project = ProjectId::new();
        let data =
            RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Focus test");
        (root, executor, data)
    }

    fn close_test_harness<'a>(
        test_cx: &'a mut gpui::TestAppContext,
        data: &RuntimeProjectData,
    ) -> (
        Entity<ComposerCloseHarness>,
        &'a mut gpui::VisualTestContext,
    ) {
        test_cx.add_window_view(|window, cx| {
            let shell = cx.new(|cx| {
                AppShell::new(
                    window,
                    cx,
                    crate::launch::AppLaunch {
                        data_dir: None,
                        fixture: Some(crate::fixtures::fixture_snapshot(
                            crate::fixtures::AppScreen::NoSeats,
                        )),
                        provider_usage_fixture: None,
                        capture_decision: None,
                        capture_answered: false,
                        capture_retry_proposal: false,
                    },
                )
            });
            let shell_ref = shell.downgrade();
            let composer = cx.new(|cx| {
                let mut composer =
                    NewWorkComposer::new_closed_for_test(data.clone(), shell_ref, window, cx);
                composer.open = true;
                composer.focus_editor(window, cx);
                composer
            });
            ComposerCloseHarness { shell, composer }
        })
    }

    #[gpui::test]
    fn escape_closes_composer_and_restores_shell_focus(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);

        window.simulate_keystrokes("escape");

        window.update(|window, cx| {
            let harness = harness.read(cx);
            assert!(!harness.composer.read(cx).is_open());
            assert!(
                harness
                    .shell
                    .read(cx)
                    .focus_handle
                    .contains_focused(window, cx)
            );
        });
    }

    #[gpui::test]
    fn tab_traverses_composer_controls_and_escape_restores_shell_focus(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let (editor_focus, schedule_focus, project_focus, seat_focus, voice_focus) =
            window.update(|_, cx| {
                let composer = harness.read(cx).composer.clone();
                let composer = composer.read(cx);
                (
                    composer.editor.read(cx).focus_handle(cx),
                    composer.schedule_focus.clone(),
                    composer.focus_handles.project.clone(),
                    composer.focus_handles.seat.clone(),
                    composer.focus_handles.voice.clone(),
                )
            });

        window.simulate_input("hi");
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&schedule_focus));
        });

        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&project_focus));
        });

        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&seat_focus));
        });

        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&voice_focus));
        });

        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&editor_focus));
        });

        window.simulate_keystrokes("shift-tab");
        window.update(|window, cx| {
            assert_eq!(
                window.focused(cx).as_ref(),
                Some(&voice_focus),
                "Shift+Tab from the textarea wraps to the last enabled control"
            );
        });

        window.simulate_keystrokes("escape");
        window.update(|window, cx| {
            let harness = harness.read(cx);
            assert!(!harness.composer.read(cx).is_open());
            assert!(
                harness
                    .shell
                    .read(cx)
                    .focus_handle
                    .contains_focused(window, cx)
            );
        });
    }

    #[gpui::test]
    fn tab_on_an_empty_draft_moves_to_schedule_without_inserting_indentation(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let (editor, schedule_focus) = window.update(|_, cx| {
            let composer = harness.read(cx).composer.clone();
            let composer = composer.read(cx);
            (composer.editor.clone(), composer.schedule_focus.clone())
        });

        window.simulate_keystrokes("tab");

        window.update(|window, cx| {
            assert!(
                editor.read(cx).value().is_empty(),
                "Tab must not indent the draft"
            );
            assert_eq!(window.focused(cx).as_ref(), Some(&schedule_focus));
        });
    }

    #[gpui::test]
    fn shift_tab_from_the_textarea_wraps_to_the_last_enabled_control(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let (editor_focus, voice_focus) = window.update(|_, cx| {
            let composer = harness.read(cx).composer.clone();
            let composer = composer.read(cx);
            (
                composer.editor.read(cx).focus_handle(cx),
                composer.focus_handles.voice.clone(),
            )
        });
        window.simulate_input("hi");
        window.simulate_keystrokes("shift-tab");
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&voice_focus));
            assert!(!editor_focus.contains_focused(window, cx));
        });
    }

    #[gpui::test]
    fn start_work_uses_the_custom_binding_instead_of_the_old_default(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let keymap_dir = tempfile::tempdir().expect("isolated keymap directory");
        let mut keymap = KeymapState::with_path(keymap_dir.path().join("keymap.json"));
        keymap
            .set(ActionId::StartWork, Some("ctrl-enter".to_owned()))
            .expect("bind Start work to Control-Enter");
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| {
            cx.set_global(keymap);
            let composer = harness.read(cx).composer.clone();
            composer.update(cx, |composer, cx| composer.focus_editor(window, cx));
            assert!(
                composer
                    .read(cx)
                    .editor
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
            );
        });

        window.simulate_keystrokes("cmd-enter");
        window.update(|_, cx| {
            assert!(!harness.read(cx).composer.read(cx).submit_attempted);
        });

        window.simulate_keystrokes("ctrl-enter");
        window.update(|_, cx| {
            let composer = harness.read(cx).composer.read(cx);
            assert!(composer.submit_attempted);
            assert_eq!(
                composer.status.error.as_deref(),
                Some("Choose a project before starting work.")
            );
        });
    }

    #[gpui::test]
    fn unbinding_start_work_disables_the_old_default_chord(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let keymap_dir = tempfile::tempdir().expect("isolated keymap directory");
        let mut keymap = KeymapState::with_path(keymap_dir.path().join("keymap.json"));
        keymap
            .set(ActionId::StartWork, None)
            .expect("unbind Start work");
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| {
            cx.set_global(keymap);
            let composer = harness.read(cx).composer.clone();
            composer.update(cx, |composer, cx| composer.focus_editor(window, cx));
            assert!(
                composer
                    .read(cx)
                    .editor
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
            );
        });

        window.simulate_keystrokes("cmd-enter");

        window.update(|_, cx| {
            assert!(!harness.read(cx).composer.read(cx).submit_attempted);
        });
    }

    #[gpui::test]
    fn successful_submit_completion_restores_shell_focus(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);

        window.update(|window, cx| {
            let composer = harness.read(cx).composer.clone();
            composer.update(cx, |composer, cx| {
                let task = TaskId::new();
                let (provisional_tx, provisional) = tokio::sync::broadcast::channel(1);
                drop(provisional_tx);
                let (_completion_tx, completion) = tokio::sync::oneshot::channel();
                let (finished_tx, finished) = tokio::sync::watch::channel(false);
                drop(finished_tx);
                composer.complete_start(
                    Ok(StartedRun {
                        project: ProjectId::new(),
                        task,
                        owner: SeatId::new(),
                        run: RunId::new(),
                        attempt: AttemptId::new(),
                        provisional,
                        completion,
                        finished,
                    }),
                    task,
                    "Focus test".to_owned(),
                    window,
                    cx,
                );
            });
            let harness = harness.read(cx);
            assert!(!harness.composer.read(cx).is_open());
            assert!(
                harness
                    .shell
                    .read(cx)
                    .focus_handle
                    .contains_focused(window, cx)
            );
        });
    }

    #[gpui::test]
    fn clicking_outside_composer_closes_it_and_restores_shell_focus(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);

        window.simulate_click(gpui::point(px(12.), px(700.)), gpui::Modifiers::default());

        window.update(|window, cx| {
            let harness = harness.read(cx);
            assert!(!harness.composer.read(cx).is_open());
            assert!(
                harness
                    .shell
                    .read(cx)
                    .focus_handle
                    .contains_focused(window, cx)
            );
        });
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
            command_instruction: None,
        };
        let input = work_input(&draft, SeatId::new()).unwrap();
        assert_eq!(input.outcome, ask);
        assert_eq!(input.title.chars().count(), MAX_TITLE_CHARS + 1);
        assert!(input.title.ends_with('…'));
        assert_eq!(input.scope.mission(), None);
    }

    #[test]
    fn prompt_command_work_keeps_expansion_and_original_message_as_separate_layers() {
        let draft = WorkDraft {
            project: Some(ProjectId::new()),
            ask: "/review src/main.rs".to_owned(),
            command_instruction: Some(
                "<hull-command name=\"/review\" source=\"project\">Review this file</hull-command>"
                    .to_owned(),
            ),
            ..WorkDraft::default()
        };

        let plan = work_start_plan(&draft, SeatId::new()).expect("nonempty prompt creates plan");
        let content = plan.authored_message.content();
        assert_eq!(content.len(), 2);
        assert!(matches!(
            &content[0],
            ContentBlock::Text { text } if text.contains("Review this file")
        ));
        assert!(matches!(
            &content[1],
            ContentBlock::Text { text } if text == "/review src/main.rs"
        ));
    }

    #[test]
    fn auto_start_uses_candidate_only_for_authoritative_empty_roster() {
        let candidate = SeatId::new();
        let existing = SeatId::new();
        assert_eq!(start_owner(None, &[], true, candidate), Some(candidate));
        assert_eq!(start_owner(None, &[], false, candidate), None);
        assert_eq!(
            start_owner(None, &[existing], false, candidate),
            Some(existing)
        );
        assert_eq!(start_owner(Some(existing), &[], true, candidate), None);
    }

    #[gpui::test]
    fn default_start_work_binding_submits_while_plain_enter_inserts_a_newline(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| {
            cx.set_global(KeymapState::default());
            let composer = harness.read(cx).composer.clone();
            composer.update(cx, |composer, cx| composer.focus_editor(window, cx));
            assert!(
                composer
                    .read(cx)
                    .editor
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
            );
        });

        window.simulate_keystrokes("enter");
        window.update(|_, cx| {
            let composer = harness.read(cx).composer.read(cx);
            assert_eq!(composer.editor.read(cx).value(), "\n");
            assert!(!composer.submit_attempted);
        });

        window.simulate_keystrokes("cmd-enter");
        window.update(|_, cx| {
            let composer = harness.read(cx).composer.read(cx);
            assert!(composer.submit_attempted);
            assert_eq!(
                composer.status.error.as_deref(),
                Some("Choose a project before starting work.")
            );
        });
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
