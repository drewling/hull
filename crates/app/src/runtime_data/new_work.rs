//! New Work composer: durable, project-scoped ad-hoc work entry.
use std::collections::BTreeMap;

use gpui::{Context, Entity, Focusable, Render, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, Textarea, TextareaState},
};
use hull_core::{
    CommandId, ProjectId, QueueItemId, Scope, SeatAttention, SeatId, SeatLifecycleState, SeatView,
    SeatViewSnapshot, TaskId, ViewAvailability,
};
use hull_runtime::RuntimeCommand;
use hull_store::{CreateWorkInput, ProjectListItem};

use crate::{shell::runtime_data::RuntimeProjectData, theme::Theme};

const PROJECT_PAGE_SIZE: usize = 500;
const MAX_TITLE_CHARS: usize = 96;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum WorkTiming {
    #[default]
    RunNow,
    Schedule,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct WorkDraft {
    pub project: Option<ProjectId>,
    pub ask: String,
    pub seat: Option<SeatId>,
    pub timing: WorkTiming,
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
        if self.timing == WorkTiming::Schedule {
            return Some("Scheduling will be available with routine creation");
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

/// Picks a stable eligible seat when the user leaves assignment on Auto.
/// Running, blocked, failed, stale, and uncertain seats are not picked.
pub(crate) fn auto_seat(snapshot: &SeatViewSnapshot) -> Option<SeatId> {
    if !matches!(snapshot.availability, ViewAvailability::Available(())) {
        return None;
    }
    snapshot
        .seats
        .iter()
        .filter(|seat| seat_is_eligible(seat))
        .min_by_key(|seat| (auto_seat_priority(seat), seat.seat))
        .map(|seat| seat.seat)
}

fn auto_seat_priority(seat: &SeatView) -> u8 {
    match &seat.lifecycle {
        ViewAvailability::Available(
            SeatLifecycleState::Awake | SeatLifecycleState::IdlePending,
        ) => 0,
        ViewAvailability::Available(SeatLifecycleState::Dormant) => 1,
        ViewAvailability::Unavailable
        | ViewAvailability::Unsupported
        | ViewAvailability::Unknown => 2,
    }
}

fn seat_is_eligible(seat: &hull_core::SeatView) -> bool {
    seat.attention == SeatAttention::None
        && matches!(
            &seat.lifecycle,
            ViewAvailability::Available(
                SeatLifecycleState::Awake
                    | SeatLifecycleState::IdlePending
                    | SeatLifecycleState::Dormant
            )
        )
        && matches!(&seat.current_run, ViewAvailability::Available(None))
}

pub(crate) fn work_input(draft: &WorkDraft, owner: SeatId) -> Option<CreateWorkInput> {
    let project = draft.project?;
    let ask = draft.ask.trim();
    if ask.is_empty() || draft.timing != WorkTiming::RunNow {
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

fn task_title(ask: &str) -> String {
    let first_line = ask.lines().next().unwrap_or(ask).trim();
    let mut title = first_line.chars().take(MAX_TITLE_CHARS).collect::<String>();
    if ask.lines().count() > 1 || first_line.chars().count() > MAX_TITLE_CHARS {
        title.push('…');
    }
    title
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StartedWork {
    pub project_name: String,
}

#[derive(Clone, Debug, Default)]
struct ComposerStatus {
    projects: Vec<ProjectListItem>,
    selected_project: Option<ProjectId>,
    seat_selection: Option<crate::shell::runtime_data::ProjectSelection>,
    seats: Vec<hull_core::SeatView>,
    projects_loaded: bool,
    seats_loaded: bool,
    error: Option<String>,
    pending: Option<CreateWorkInput>,
    started_work: Option<StartedWork>,
    submitting: bool,
}

pub(crate) struct NewWorkComposer {
    data: RuntimeProjectData,
    editor: Entity<TextareaState>,
    _editor_subscription: Subscription,
    status: ComposerStatus,
    open: bool,
    submit_attempted: bool,
    drafts: BTreeMap<ProjectId, WorkDraft>,
}

impl NewWorkComposer {
    pub(crate) fn new(
        data: RuntimeProjectData,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor =
            cx.new(|cx| TextareaState::new(window, cx).placeholder("What should this project do?"));
        let subscription = cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(project) = this.status.selected_project {
                    let draft = this.drafts.entry(project).or_insert_with(|| WorkDraft {
                        project: Some(project),
                        ..WorkDraft::default()
                    });
                    draft.ask = editor.read(cx).value().to_string();
                }
                this.status.pending = None;
                this.status.error = None;
                cx.notify();
            }
        });
        let mut composer = Self {
            data,
            editor,
            _editor_subscription: subscription,
            status: ComposerStatus::default(),
            open: false,
            submit_attempted: false,
            drafts: BTreeMap::new(),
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

    pub(crate) fn close(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.status.error = None;
        cx.notify();
    }

    pub(crate) fn take_started_work(&mut self) -> Option<StartedWork> {
        self.status.started_work.take()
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
        self.status.seats_loaded = false;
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
                        this.status.seats = snapshot.seats;
                        this.status.seats_loaded = true;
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
        let choices = self
            .status
            .seats
            .iter()
            .filter(|seat| seat_is_eligible(seat))
            .map(|seat| seat.seat)
            .collect::<Vec<_>>();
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
        let selected = draft
            .seat
            .filter(|selected| {
                self.status
                    .seats
                    .iter()
                    .any(|seat| seat.seat == *selected && seat_is_eligible(seat))
            })
            .or_else(|| {
                if draft.seat.is_some() {
                    return None;
                }
                let snapshot = SeatViewSnapshot {
                    project,
                    cursor: hull_core::EventCursor::new(0),
                    observed_at: hull_core::Timestamp::now(),
                    availability: ViewAvailability::Available(()),
                    seats: self.status.seats.clone(),
                };
                auto_seat(&snapshot)
            });
        let Some(owner) = selected else {
            self.status.error =
                Some("No available seat. Choose a seat or try again later.".to_owned());
            cx.notify();
            return;
        };
        let input = self
            .status
            .pending
            .clone()
            .or_else(|| work_input(&draft, owner));
        let Some(input) = input else {
            self.status.error = Some("Add an ask and choose Run now.".to_owned());
            cx.notify();
            return;
        };
        self.submit(input, cx);
    }

    fn submit(&mut self, input: CreateWorkInput, cx: &mut Context<Self>) {
        self.status.pending = Some(input.clone());
        self.status.submitting = true;
        self.status.error = None;
        let data = self
            .data
            .for_project(input.scope.project(), self.data.project_name().to_owned());
        let task = input.task;
        let project = input.scope.project();
        let project_name = self
            .status
            .projects
            .iter()
            .find(|item| item.id == project)
            .map_or_else(
                || self.data.project_name().to_owned(),
                |item| item.name.clone(),
            );
        let command = RuntimeCommand::CreateWork { input };
        cx.spawn(async move |this, cx| {
            let result = data.submit_work_command(command).await;
            let _ = this.update(cx, |this, cx| {
                this.status.submitting = false;
                match result {
                    Ok(receipt) if receipt.task == Some(task) => {
                        this.status.pending = None;
                        this.status.started_work = Some(StartedWork {
                            project_name,
                        });
                        this.open = false;
                    }
                    Ok(_) => {
                        this.status.error = Some(
                            "The commit returned without a task ID. Retry will check the same request."
                                .to_owned(),
                        );
                    }
                    Err(error) => {
                        this.status.error = Some(format!(
                            "Could not confirm start: {error}. Retry uses the same request."
                        ));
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
        } else if event.keystroke.modifiers.platform && key.eq_ignore_ascii_case("enter") {
            self.begin_submit(cx);
            window.prevent_default();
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
        let project = self
            .status
            .projects
            .iter()
            .find(|item| Some(item.id) == self.status.selected_project);
        let project_name =
            project.map_or_else(|| "Choose project".to_owned(), |item| item.name.clone());
        let draft = self
            .status
            .selected_project
            .and_then(|project| self.drafts.get(&project))
            .cloned()
            .unwrap_or_default();
        let has_project = self.status.selected_project.is_some();
        let validation = draft.validation_reason(self.status.projects_loaded, has_project);
        let visible_validation = draft.visible_validation_reason(
            self.status.projects_loaded,
            has_project,
            self.submit_attempted,
        );
        let auto_owner = self.status.selected_project.and_then(|project| {
            auto_seat(&SeatViewSnapshot {
                project,
                cursor: hull_core::EventCursor::new(0),
                observed_at: hull_core::Timestamp::now(),
                availability: ViewAvailability::Available(()),
                seats: self.status.seats.clone(),
            })
        });
        let selected_owner = draft.seat.filter(|selected| {
            self.status
                .seats
                .iter()
                .any(|seat| seat.seat == *selected && seat_is_eligible(seat))
        });
        let start_reason = if let Some(reason) = visible_validation {
            Some(reason)
        } else if !self.status.seats_loaded {
            Some("Loading available seats")
        } else if draft.seat.is_some() && selected_owner.is_none() {
            Some("That seat is unavailable. Choose another seat or Auto.")
        } else if draft.seat.is_none() && auto_owner.is_none() {
            Some("No available seat. Choose a seat or try again later.")
        } else if self.status.submitting {
            Some("Starting work")
        } else {
            None
        };
        let seat_label = draft
            .seat
            .and_then(|seat| self.status.seats.iter().find(|item| item.seat == seat))
            .map_or_else(|| "Auto".to_owned(), |seat| seat.display_name.clone());
        let start_disabled = validation.is_some()
            || !self.status.seats_loaded
            || draft.seat.is_some() && selected_owner.is_none()
            || auto_owner.is_none() && draft.seat.is_none()
            || self.status.submitting;
        let sheet = div()
            .w(px(640.))
            .max_w(px(640.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(20.))
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .shadow_lg()
            .text_color(theme.text)
            .on_key_down(cx.listener(|this, event, window, cx| {
                this.handle_key_down(event, window, cx);
            }))
            .child(Self::render_project_row(&project_name, &theme, cx))
            .child(self.render_ask_editor(&theme, window, cx))
            .child(self.render_controls(&seat_label, start_disabled, cx))
            .child(self.render_status(start_reason, &theme, cx));
        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0000_0000))
            .occlude()
            .child(sheet)
            .into_any_element()
    }
}

impl NewWorkComposer {
    fn render_ask_editor(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let border_color = if self.editor.read(cx).focus_handle(cx).is_focused(window) {
            theme.focus
        } else {
            theme.border
        };
        div()
            .w_full()
            .rounded(px(6.))
            .border_1()
            .border_color(border_color)
            .child(
                Textarea::new(&self.editor)
                    .bordered(false)
                    .h(px(148.))
                    .w_full(),
            )
    }

    fn render_project_row(
        project_name: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(theme.text_muted)
            .child("Project")
            .child(
                Button::new("new-work-project")
                    .label(project_name.to_owned())
                    .small()
                    .ghost()
                    .dropdown_caret(true)
                    .on_click(cx.listener(|this, _, window, cx| this.next_project(window, cx))),
            )
            .child(div().flex_1())
            .child("Esc to close")
            .into_any_element()
    }

    fn render_controls(
        &mut self,
        seat_label: &str,
        start_disabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(chip("Ad-hoc", "new-work-mode"))
            .child(
                Button::new("new-work-seat")
                    .label(format!("Seat: {seat_label}"))
                    .small()
                    .ghost()
                    .dropdown_caret(true)
                    .on_click(cx.listener(|this, _, _, cx| this.cycle_seat(cx))),
            )
            .child(
                Button::new("new-work-model")
                    .label("Model: Seat default")
                    .small()
                    .ghost()
                    .disabled(true),
            )
            .child(div().flex_1())
            .child(
                Button::new("new-work-start")
                    .label(if self.status.submitting {
                        "Starting…"
                    } else {
                        "Start"
                    })
                    .small()
                    .primary()
                    .disabled(start_disabled)
                    .on_click(cx.listener(|this, _, _, cx| this.begin_submit(cx))),
            )
            .into_any_element()
    }

    fn render_status(
        &mut self,
        start_reason: Option<&'static str>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut status = div().flex().flex_col().gap(px(6.));
        if let Some(reason) = start_reason {
            status = status.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.text_muted)
                    .child(reason),
            );
        }
        if let Some(error) = &self.status.error {
            let pending = self.status.pending.clone();
            status = status.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(theme.status_error)
                    .child(error.clone())
                    .child(
                        Button::new("new-work-retry")
                            .label("Retry")
                            .small()
                            .ghost()
                            .disabled(pending.is_none() || self.status.submitting)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(input) = this.status.pending.clone() {
                                    this.submit(input, cx);
                                }
                            })),
                    ),
            );
        }
        status.into_any_element()
    }
}

fn chip(label: &'static str, id: &'static str) -> impl IntoElement {
    Button::new(id).label(label).small().ghost().disabled(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    use hull_core::{
        DeliveryGuardState, DeliveryPolicy, ExecutionState, LastActivity, QuiescenceState,
        SeatDeliveryControl,
    };

    fn seat_view(seat: SeatId, lifecycle: SeatLifecycleState) -> SeatView {
        SeatView {
            project: ProjectId::new(),
            seat,
            pod: ViewAvailability::Unknown,
            generation: ViewAvailability::Unknown,
            display_name: "seat".to_owned(),
            lifecycle: ViewAvailability::Available(lifecycle),
            attention: SeatAttention::None,
            current_task: ViewAvailability::Available(None),
            current_run: ViewAvailability::Available(None),
            route_label: ViewAvailability::Unknown,
            last_activity: LastActivity::NeverActive,
            usage: ViewAvailability::Unknown,
            delivery: SeatDeliveryControl {
                desired_policy: ViewAvailability::Available(DeliveryPolicy::Automatic),
                effective_guard: DeliveryGuardState::Open,
                execution: ExecutionState::Idle,
                quiescence: QuiescenceState::Quiescent,
                control_revision: ViewAvailability::Available(0),
                held_delivery_count: ViewAvailability::Available(0),
                reason: None,
            },
        }
    }

    fn seat_snapshot(seats: Vec<SeatView>) -> SeatViewSnapshot {
        SeatViewSnapshot {
            project: ProjectId::new(),
            cursor: hull_core::EventCursor::new(0),
            observed_at: hull_core::Timestamp::now(),
            availability: ViewAvailability::Available(()),
            seats,
        }
    }

    #[test]
    fn composer_requires_project_and_nonempty_ask_and_disables_schedule() {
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
        draft.timing = WorkTiming::Schedule;
        assert_eq!(
            draft.validation_reason(true, true),
            Some("Scheduling will be available with routine creation")
        );
    }

    #[test]
    fn work_input_preserves_plain_text_and_bounds_title() {
        let ask = format!("{}\nsecond line", "a".repeat(120));
        let draft = WorkDraft {
            project: Some(ProjectId::new()),
            ask: ask.clone(),
            seat: None,
            timing: WorkTiming::RunNow,
        };
        let input = work_input(&draft, SeatId::new()).unwrap();
        assert_eq!(input.outcome, ask);
        assert_eq!(input.title.chars().count(), MAX_TITLE_CHARS + 1);
        assert!(input.title.ends_with('…'));
        assert_eq!(input.scope.mission(), None);
    }

    #[test]
    fn auto_prefers_awake_or_idle_pending_seats_before_never_woken_dormant_seats() {
        let dormant = SeatId::new();
        let preferred = SeatId::new();
        let snapshot = seat_snapshot(vec![
            seat_view(dormant, SeatLifecycleState::Dormant),
            seat_view(preferred, SeatLifecycleState::IdlePending),
        ]);

        assert_eq!(auto_seat(&snapshot), Some(preferred));
    }

    #[test]
    fn auto_selects_a_never_woken_dormant_seat_when_it_is_the_only_eligible_seat() {
        let dormant = SeatId::new();
        let snapshot = seat_snapshot(vec![seat_view(dormant, SeatLifecycleState::Dormant)]);

        assert_eq!(auto_seat(&snapshot), Some(dormant));
    }

    #[test]
    fn auto_does_not_select_dormant_seats_with_attention_or_active_runs() {
        let mut blocked = seat_view(SeatId::new(), SeatLifecycleState::Dormant);
        blocked.attention = SeatAttention::Unknown;
        let mut active = seat_view(SeatId::new(), SeatLifecycleState::Dormant);
        active.current_run = ViewAvailability::Available(Some(hull_core::RunId::new()));

        assert_eq!(auto_seat(&seat_snapshot(vec![blocked, active])), None);
    }
}
