//! New Work composer: durable, project-scoped ad-hoc work entry.
#[path = "new_work/command.rs"]
mod command;
#[path = "new_work/input.rs"]
mod input;
#[cfg(test)]
#[path = "new_work/project_selection_tests.rs"]
mod project_selection_tests;
use super::model_picker;
#[path = "new_work/read.rs"]
mod read;
#[cfg(target_os = "macos")]
#[path = "new_work/voice.rs"]
mod voice;
#[cfg(test)]
use crate::keymap::ActionId;
#[cfg(target_os = "macos")]
use crate::voice_capture::{VoiceHost, VoiceState};
#[cfg(test)]
use command::work_input;
#[cfg(test)]
use command::work_start_plan;
use input::matches_start_work_press_enter;

use std::collections::BTreeMap;

use std::rc::Rc;

use gpui::{
    Context, Entity, FocusHandle, Focusable, MouseButton, Render, StatefulInteractiveElement,
    Subscription, Window, div, prelude::*, px,
};
use gpui_component::input::{InputEvent, Position, TextareaState};
#[cfg(test)]
use hull_core::{AttemptId, ContentBlock, RunId, TaskId};
#[cfg(target_os = "macos")]
use hull_core::{DraftRevision, VoiceTargetId};
use hull_core::{ProjectId, SeatId};
use hull_runtime::{PROVIDER_CHECK_FAILED_MESSAGE, ProjectListItem, SeatModelUnavailableReason};

use crate::{
    composer_pill::{
        ComposerFocusMode, ComposerPill, ComposerPillFocusHandles, ComposerPillHandlers,
        ComposerPillProps, ModelChipState, NEW_WORK_EXAMPLES,
    },
    keymap::KeymapState,
    shell::{
        AppShell,
        runtime_data::{RuntimeProjectData, StartedRun, WorkStartOutcome, WorkStartPlan},
    },
    theme::{COMPOSER_MAX_WIDTH, TITLE_SIZE, Theme, spacing},
};

const PROJECT_PAGE_SIZE: usize = 500;
const MAX_TITLE_CHARS: usize = 96;
const MODEL_ROUTE_UNAVAILABLE_MESSAGE: &str = "Choose a model first.";

fn unavailable_model_status(picker: &model_picker::ModelPicker) -> String {
    unavailable_model_reason(picker.unavailable_reason()).to_owned()
}

fn unavailable_model_reason(reason: Option<SeatModelUnavailableReason>) -> &'static str {
    match reason {
        Some(SeatModelUnavailableReason::HostRouteSettingsUnavailable) => {
            PROVIDER_CHECK_FAILED_MESSAGE
        }
        Some(SeatModelUnavailableReason::NoHostDefault) => {
            "No default provider route is configured."
        }
        Some(SeatModelUnavailableReason::RouteRemoved) => {
            "The saved provider route is no longer available."
        }
        Some(SeatModelUnavailableReason::RouteSourceChanged) => {
            "Provider routing settings changed."
        }
        Some(SeatModelUnavailableReason::ProviderRegistrationMissing) => {
            "The saved provider is not available."
        }
        None => "The saved model route is unavailable.",
    }
}

fn unavailable_model_send_blocker(
    chip_state: ModelChipState,
    routine_selected: bool,
    explicit_seat_selected: bool,
) -> Option<&'static str> {
    (!routine_selected && explicit_seat_selected && chip_state == ModelChipState::Unavailable)
        .then_some(MODEL_ROUTE_UNAVAILABLE_MESSAGE)
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct WorkDraft {
    pub project: Option<ProjectId>,
    pub ask: String,
    pub seat: Option<SeatId>,
    pub command_instruction: Option<String>,
    pub routine_intent: bool,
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

pub(crate) struct StartedWork {
    pub project_name: String,
    pub run: StartedRun,
    pub authored_message: Option<hull_core::Message>,
}

pub(crate) struct QueuedRoutineIntent {
    pub project: ProjectId,
    pub owner: SeatId,
    pub project_name: String,
}

pub(crate) struct QueuedWork {
    pub project: ProjectId,
    pub owner: SeatId,
    pub project_name: String,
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
    queued_work: Option<QueuedWork>,
    queued_routine: Option<QueuedRoutineIntent>,
    routine_notice: Option<String>,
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
    error: Option<String>,
    send_disabled_reason: Option<String>,
    progress: Option<String>,
}

pub(crate) struct NewWorkComposer {
    data: RuntimeProjectData,
    shell: gpui::WeakEntity<AppShell>,
    editor: Entity<TextareaState>,
    window_handle: gpui::AnyWindowHandle,
    focus_group: FocusHandle,
    schedule_focus: FocusHandle,
    routine_focus: FocusHandle,
    focus_handles: ComposerPillFocusHandles,
    _editor_subscription: Subscription,
    status: ComposerStatus,
    model_picker: Entity<model_picker::ModelPicker>,
    open: bool,
    submit_attempted: bool,
    drafts: BTreeMap<ProjectId, WorkDraft>,
    #[cfg(target_os = "macos")]
    voice: crate::voice_capture::VoiceCapture,
    #[cfg(target_os = "macos")]
    voice_target_id: VoiceTargetId,
    #[cfg(target_os = "macos")]
    draft_revision: DraftRevision,
}

impl NewWorkComposer {
    fn error_message(&self, visible_validation: Option<&str>) -> Option<String> {
        if !self.submit_attempted {
            return None;
        }
        self.status
            .error
            .clone()
            .or_else(|| visible_validation.map(str::to_owned))
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn focus_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn fill_example(&mut self, ask: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.status.submitting {
            return;
        }
        #[cfg(target_os = "macos")]
        if self.voice.state.is_active() {
            return;
        }
        if let Some(project) = self.status.selected_project {
            let draft = self.drafts.entry(project).or_insert_with(|| WorkDraft {
                project: Some(project),
                ..WorkDraft::default()
            });
            ask.clone_into(&mut draft.ask);
            draft.command_instruction = None;
        }
        self.status.pending = None;
        self.status.error = None;
        self.status.seat_ready_for_pending = false;
        self.status.progress = None;
        self.submit_attempted = false;
        self.editor.update(cx, |editor, cx| {
            editor.set_value(ask.to_owned(), window, cx);
            editor.set_selected_range(ask.len()..ask.len(), cx);
        });
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(crate) fn set_routine_intent(&mut self, routine_intent: bool, cx: &mut Context<Self>) {
        let Some(project) = self.status.selected_project else {
            self.status.error = Some("Choose a project before selecting routine intent.".into());
            self.submit_attempted = true;
            cx.notify();
            return;
        };
        let draft = self.drafts.entry(project).or_insert_with(|| WorkDraft {
            project: Some(project),
            ..WorkDraft::default()
        });
        draft.routine_intent = routine_intent;
        self.status.error = None;
        self.submit_attempted = false;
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
        if let Some(reason) = draft.validation_reason(self.status.projects_loaded, true) {
            return Some(reason);
        }
        (!draft.routine_intent && self.has_authoritatively_empty_roster())
            .then(|| self.data.default_route_presentation().disabled_reason)
            .flatten()
            .map(|_| "Check provider sign-in and route settings")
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
        let project_name = if self.status.projects_loaded && self.status.projects.is_empty() {
            "No project".to_owned()
        } else {
            project.map_or_else(
                || {
                    if self.status.selected_project.is_some() {
                        self.data.project_name().to_owned()
                    } else {
                        "Choose project".to_owned()
                    }
                },
                |item| item.name.clone(),
            )
        };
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
        let default_route = self.data.default_route_presentation();
        let seat_name = draft
            .seat
            .and_then(|seat| self.status.seats.iter().find(|item| item.seat == seat))
            .map_or_else(|| "Auto".to_owned(), |seat| seat.display_name.clone());
        let seat_label = format!("Seat · {seat_name}");
        let has_authoritatively_empty_roster = self.has_authoritatively_empty_roster();
        let send_disabled_reason = if !draft.routine_intent && has_authoritatively_empty_roster {
            // No existing seat can supply its saved route, so a new seat needs the host default.
            default_route.disabled_reason.clone()
        } else {
            None
        };
        let send_disabled_reason = send_disabled_reason.or_else(|| {
            draft
                .ask
                .trim()
                .is_empty()
                .then(|| "Write a task to start.".to_owned())
        });
        let error = self.error_message(visible_validation);

        ComposerPresentation {
            project_name,
            seat_label,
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

    #[allow(clippy::too_many_lines)] // Keeps composer entity, event subscription, and initial state setup together.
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
                    #[cfg(target_os = "macos")]
                    {
                        let current_text = editor.read(cx).value().to_string();
                        if matches!(this.voice.state, VoiceState::Draft)
                            && this.voice.inserted_text.as_deref() != Some(current_text.as_str())
                        {
                            this.voice.draft_edited = true;
                        }
                        if !matches!(this.voice.state, VoiceState::Draft) {
                            this.draft_revision = this.draft_revision.next().unwrap_or_else(|| {
                                this.voice_target_id = VoiceTargetId::new();
                                DraftRevision::default()
                            });
                        }
                        this.invalidate_voice_for_text_change(cx);
                    }
                    cx.notify();
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        let model_picker = model_picker::create(data.clone(), cx);
        model_picker.update(cx, |picker, _| picker.set_close_when_unavailable(true));
        cx.observe(&model_picker, |_, _, cx| cx.notify()).detach();
        let model_focus = cx.focus_handle();
        let mut composer = Self {
            data,
            shell,
            editor,
            window_handle: window.window_handle(),
            focus_group: cx.focus_handle(),
            schedule_focus: cx.focus_handle(),
            routine_focus: cx.focus_handle(),
            focus_handles: ComposerPillFocusHandles {
                close: cx.focus_handle(),
                project: cx.focus_handle(),
                seat: cx.focus_handle(),
                model: model_focus.clone(),
                provider_settings: model_focus,
                model_chip_state: Rc::new(std::cell::Cell::new(ModelChipState::Ready)),
                voice: cx.focus_handle(),
                voice_cancel: cx.focus_handle(),
                voice_stop: cx.focus_handle(),
                voice_discard: cx.focus_handle(),
                send: cx.focus_handle(),
                examples: (0..NEW_WORK_EXAMPLES.len())
                    .map(|_| cx.focus_handle())
                    .collect(),
                recovery_actions: Vec::new(),
            },
            _editor_subscription: subscription,
            status: ComposerStatus::default(),
            model_picker,
            open: false,
            submit_attempted: false,
            drafts: BTreeMap::new(),
            #[cfg(target_os = "macos")]
            voice: crate::voice_capture::VoiceCapture::default(),
            #[cfg(target_os = "macos")]
            voice_target_id: VoiceTargetId::new(),
            #[cfg(target_os = "macos")]
            draft_revision: DraftRevision::default(),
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
        let cursor_position = Position {
            line: 0,
            character: u32::try_from(command_text.chars().count()).unwrap_or(u32::MAX),
        };
        self.editor.update(cx, |editor, cx| {
            editor.set_value(command_text, window, cx);
            editor.set_cursor_position(cursor_position, window, cx);
        });
    }

    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        {
            self.cancel_voice_capture(cx);
        }
        self.open = false;
        self.status.error = None;
        let _ = self.shell.update(cx, |shell, cx| {
            shell.restore_focus_after_new_work(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn resume_after_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.editor.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(crate) fn take_started_work(&mut self) -> Option<StartedWork> {
        self.status.started_work.take()
    }

    pub(crate) fn take_queued_routine(&mut self) -> Option<QueuedRoutineIntent> {
        self.status.queued_routine.take()
    }

    pub(crate) fn take_queued_work(&mut self) -> Option<QueuedWork> {
        self.status.queued_work.take()
    }

    pub(crate) fn take_routine_notice(&mut self) -> Option<String> {
        self.status.routine_notice.take()
    }

    fn has_authoritatively_empty_roster(&self) -> bool {
        self.status.roster_authority == RosterAuthority::Authoritative
            && self.status.seats.is_empty()
    }

    fn model_picker_seat(&self) -> Option<SeatId> {
        let project = self.status.selected_project?;
        let selected = self.drafts.get(&project).and_then(|draft| draft.seat);
        selected
            .filter(|seat| self.status.seats.iter().any(|item| item.seat == *seat))
            // Auto's final owner is chosen by Store at admission. This first roster seat is only
            // the model picker's display context, never a work-start eligibility decision.
            .or_else(|| self.status.seats.first().map(|seat| seat.seat))
    }

    fn send_disabled_reason(
        &self,
        picker: &model_picker::ModelPicker,
        chip_state: ModelChipState,
        selected_draft: Option<&WorkDraft>,
        fallback: Option<String>,
    ) -> Option<String> {
        let routine_selected = selected_draft.is_some_and(|draft| draft.routine_intent);
        let explicit_seat_selected = selected_draft
            .and_then(|draft| draft.seat)
            .is_some_and(|seat| self.status.seats.iter().any(|item| item.seat == seat));
        picker
            .submission_blocker()
            .or_else(|| picker.first_load_blocker())
            .or_else(|| {
                unavailable_model_send_blocker(chip_state, routine_selected, explicit_seat_selected)
            })
            .map(str::to_owned)
            .or(fallback)
    }

    fn set_model_menu_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.model_picker
            .update(cx, |picker, cx| picker.set_open(open, cx));
    }

    pub(crate) fn refresh_model_selection(
        &mut self,
        events: &[hull_core::EventEnvelope],
        cx: &mut Context<Self>,
    ) {
        self.model_picker
            .update(cx, |picker, cx| picker.refresh_for_events(events, cx));
    }

    fn select_model(&mut self, target: hull_core::SeatModelTarget, cx: &mut Context<Self>) {
        self.model_picker
            .update(cx, |picker, cx| picker.select(target, cx));
    }

    fn render_handlers(cx: &mut Context<Self>) -> ComposerPillHandlers {
        #[cfg(target_os = "macos")]
        let hold_to_talk_enabled = cx
            .try_global::<crate::voice_preferences::VoicePreferences>()
            .is_none_or(|preferences| preferences.hold_to_talk);
        ComposerPillHandlers {
            close: Some(Rc::new(cx.listener(|this, _, window, cx| {
                this.close(window, cx);
            }))),
            examples: NEW_WORK_EXAMPLES
                .iter()
                .map(|example| {
                    let ask = example.1.to_owned();
                    Rc::new(cx.listener(move |this, _, window, cx| {
                        this.fill_example(&ask, window, cx);
                    })) as crate::composer_pill::Listener
                })
                .collect(),
            project: Some(Rc::new(
                cx.listener(|this, _, window, cx| this.next_project(window, cx)),
            )),
            seat: Some(Rc::new(cx.listener(|this, _, _, cx| this.cycle_seat(cx)))),
            model_choice: Some(Rc::new(cx.listener(
                |this: &mut NewWorkComposer, target: &hull_core::SeatModelTarget, _, cx| {
                    this.select_model(target.clone(), cx);
                },
            ))),
            model_menu_open: Some(Rc::new(cx.listener(|this, open: &bool, _, cx| {
                this.set_model_menu_open(*open, cx);
            }))),
            open_provider_settings: Some(Rc::new(cx.listener(|_, _, window, cx| {
                window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx);
            }))),
            schedule: Some(Rc::new(
                cx.listener(|this, _, _, cx| this.set_routine_intent(true, cx)),
            )),
            routine: Some(Rc::new(
                cx.listener(|this, _, _, cx| this.set_routine_intent(false, cx)),
            )),
            send: Some(Rc::new(cx.listener(|this, _, _, cx| this.begin_submit(cx)))),
            retry: Some(Rc::new(cx.listener(|this, _, _, cx| {
                let picker_has_error = this.model_picker.read(cx).error.is_some();
                if picker_has_error {
                    this.model_picker
                        .update(cx, |picker, cx| picker.set_open(true, cx));
                    return;
                }
                if let Some(input) = this.status.pending.clone() {
                    this.submit(input, cx);
                }
            }))),
            #[cfg(target_os = "macos")]
            voice_record: Some(Rc::new(cx.listener(|this, _, _, cx| {
                this.begin_voice_capture(cx);
            }))),
            #[cfg(target_os = "macos")]
            voice_stop: Some(Rc::new(cx.listener(|this, _, _, cx| {
                this.stop_voice_capture(cx);
            }))),
            #[cfg(target_os = "macos")]
            voice_cancel: Some(Rc::new(cx.listener(|this, _, _, cx| {
                this.cancel_voice_capture(cx);
            }))),
            #[cfg(target_os = "macos")]
            voice_discard: Some(Rc::new(cx.listener(|this, _, window, cx| {
                this.discard_voice_draft(window, cx);
            }))),
            #[cfg(not(target_os = "macos"))]
            voice_record: None,
            #[cfg(not(target_os = "macos"))]
            voice_stop: None,
            #[cfg(not(target_os = "macos"))]
            voice_cancel: None,
            #[cfg(not(target_os = "macos"))]
            voice_discard: None,
            #[cfg(target_os = "macos")]
            voice_hold_press: hold_to_talk_enabled.then(|| voice::hold_press_handler(cx)),
            #[cfg(target_os = "macos")]
            voice_hold_release: Some(voice::hold_release_handler(cx)),
            #[cfg(not(target_os = "macos"))]
            voice_hold_press: None,
            #[cfg(not(target_os = "macos"))]
            voice_hold_release: None,
            #[cfg(target_os = "macos")]
            capture_key_down: Some(Rc::new(cx.listener(|this, event, window, cx| {
                this.handle_capture_key_down(event, window, cx);
            }))),
            key_down: None,
        }
    }

    fn composer_pill(&mut self, theme: &Theme, cx: &mut Context<Self>) -> ComposerPill {
        let seat = self.model_picker_seat();
        let preview_seat_name = seat
            .as_ref()
            .and_then(|selected| self.status.seats.iter().find(|item| &item.seat == selected))
            .map(|item| item.display_name.clone());
        let data = self.data.for_project(
            self.status.selected_project.unwrap_or(self.data.project()),
            self.data.project_name(),
        );
        self.model_picker
            .update(cx, |picker, cx| picker.set_target(data, seat, cx));
        let presentation = self.presentation();
        let handlers = Self::render_handlers(cx);
        let model_picker = self.model_picker.read(cx);
        let model_chip_state = model_picker.chip_state();
        let selected_draft = self
            .status
            .selected_project
            .and_then(|project| self.drafts.get(&project));
        let explicit_seat_selected = selected_draft
            .and_then(|draft| draft.seat)
            .is_some_and(|seat| self.status.seats.iter().any(|item| item.seat == seat));
        let model_status = model_status(
            model_picker,
            (!explicit_seat_selected)
                .then_some(preview_seat_name.as_deref())
                .flatten(),
            preview_seat_name.as_deref(),
        );
        let routine_selected = selected_draft.is_some_and(|draft| draft.routine_intent);
        let pill = ComposerPill::new(ComposerPillProps {
            id_prefix: "new-work".to_owned(),
            title: Some("New work".to_owned()),
            show_examples: true,
            editor: self.editor.clone(),
            input_label: "Describe the work".to_owned(),
            input_size: TITLE_SIZE,
            send_label: "Send work".to_owned(),
            empty_send_label: "Send work unavailable: Write a task to start".to_owned(),
            project: Some(presentation.project_name),
            max_width: COMPOSER_MAX_WIDTH,
            show_schedule: true,
            show_routine: true,
            routine_selected,
            seat: Some(presentation.seat_label),
            show_model_chip: true,
            model: model_picker.label(),
            model_chip_state,
            model_status_quiet: model_chip_state == ModelChipState::Unavailable
                && !explicit_seat_selected,
            model_status,
            reserve_model_status_line: true,
            model_choices: model_picker.choices(),
            model_menu_open: model_picker.open,
            model_menu: model_picker.menu.clone(),
            model_menu_status: model_menu_status(model_picker),
            recovery_notice: None,
            error: model_picker.error.clone().or(presentation.error),
            notice: self.status.routine_notice.clone(),
            send_disabled_reason: self.send_disabled_reason(
                model_picker,
                model_chip_state,
                selected_draft,
                presentation.send_disabled_reason,
            ),
            stop_active: false,
            stop_disabled: false,
            editor_disabled: self.status.submitting,
            progress: presentation.progress,
            sending: self.status.submitting,
            theme: *theme,
            schedule_focus: self.schedule_focus.clone(),
            routine_focus: self.routine_focus.clone(),
            focus_handles: self.focus_handles.clone(),
            focus_mode: ComposerFocusMode::Modal,
        })
        .handlers(handlers);
        #[cfg(target_os = "macos")]
        let pill = {
            let (state, status) = self.voice_control_presentation();
            pill.voice_controls(state, status)
                .recording_cancel_visibility(
                    crate::voice_controls::RecordingCancelVisibility::Hidden,
                )
        };
        pill
    }
}

fn auto_unavailable_model_status(seat_name: &str) -> String {
    format!(
        "{seat_name}'s model route is unavailable. Auto picks the seat when the work is accepted."
    )
}

fn model_status(
    picker: &model_picker::ModelPicker,
    auto_preview_seat_name: Option<&str>,
    seat_name: Option<&str>,
) -> Option<String> {
    match picker.chip_state() {
        ModelChipState::Loading => None,
        ModelChipState::Unavailable => Some(auto_preview_seat_name.map_or_else(
            || unavailable_model_status(picker),
            auto_unavailable_model_status,
        )),
        ModelChipState::Ready | ModelChipState::Quiet => picker.notice(seat_name),
    }
}

fn model_menu_status(picker: &model_picker::ModelPicker) -> Option<String> {
    picker
        .error
        .clone()
        .or_else(|| picker.status.clone())
        .or_else(|| picker.credential_notice.clone())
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
        let (header, pill) = self.composer_pill(&theme, cx).split_title(window, &theme);
        let focus_group = self.focus_group.clone();
        let close_focus = self.focus_handles.close.clone();
        let viewport = window.viewport_size();
        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.overlay_scrim_strong)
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
                    .w(px(COMPOSER_MAX_WIDTH))
                    .max_w(viewport.width - px(spacing::XL))
                    .max_h(viewport.height - px(spacing::XL))
                    .flex()
                    .flex_col()
                    .min_h(px(spacing::NONE))
                    .track_focus(&self.focus_group)
                    .tab_group()
                    .tab_stop(false)
                    .capture_key_down(move |event, window, cx| {
                        if event.keystroke.key.eq_ignore_ascii_case("tab")
                            && close_focus.is_focused(window)
                        {
                            window.prevent_default();
                            crate::focus_trap::cycle_focus_within(
                                &focus_group,
                                &close_focus,
                                event.keystroke.modifiers.shift,
                                window,
                                cx,
                            );
                            cx.stop_propagation();
                        }
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx: &mut gpui::App| {
                        cx.stop_propagation();
                    })
                    .when_some(header, |this, header| {
                        this.child(
                            div()
                                .w_full()
                                .flex_shrink_0()
                                .mb(px(spacing::SM))
                                .child(header),
                        )
                    })
                    .child(
                        div()
                            .id("new-work-sheet-body")
                            .w_full()
                            .min_h(px(spacing::NONE))
                            .flex_1()
                            .overflow_y_scroll()
                            .child(pill),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auto_route_unavailable_status_names_the_preview_seat_without_claiming_fallback() {
        assert_eq!(
            auto_unavailable_model_status("Builder"),
            "Builder's model route is unavailable. Auto picks the seat when the work is accepted."
        );
    }

    #[test]
    fn unavailable_route_copy_names_the_issue_without_claiming_a_fallback() {
        assert_eq!(
            unavailable_model_reason(Some(
                SeatModelUnavailableReason::HostRouteSettingsUnavailable
            )),
            PROVIDER_CHECK_FAILED_MESSAGE
        );
        assert_eq!(
            unavailable_model_reason(Some(SeatModelUnavailableReason::NoHostDefault)),
            "No default provider route is configured."
        );
        assert_eq!(
            unavailable_model_reason(Some(SeatModelUnavailableReason::RouteRemoved)),
            "The saved provider route is no longer available."
        );
        assert!(
            !unavailable_model_reason(Some(SeatModelUnavailableReason::NoHostDefault))
                .contains("Auto")
        );
        assert_eq!(MODEL_ROUTE_UNAVAILABLE_MESSAGE, "Choose a model first.");
    }

    #[test]
    fn unavailable_model_route_blocks_explicit_run_now_but_not_auto_or_routines() {
        assert_eq!(
            unavailable_model_send_blocker(ModelChipState::Unavailable, false, true),
            Some(MODEL_ROUTE_UNAVAILABLE_MESSAGE)
        );
        assert_eq!(
            unavailable_model_send_blocker(ModelChipState::Unavailable, false, false),
            None
        );
        assert_eq!(
            unavailable_model_send_blocker(ModelChipState::Unavailable, true, true),
            None
        );
        assert_eq!(
            unavailable_model_send_blocker(ModelChipState::Ready, false, true),
            None
        );
        assert_eq!(
            unavailable_model_send_blocker(ModelChipState::Loading, false, true),
            None
        );
    }

    #[gpui::test]
    fn missing_default_route_reason_waits_for_authoritative_empty_roster(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let project = data.project();
        let (harness, window) = close_test_harness(test_cx, &data);
        let composer = window.update(|_, cx| harness.read(cx).composer.clone());
        window.update(|window, cx| {
            composer.update(cx, |composer, cx| {
                composer.status.selected_project = Some(project);
                composer.status.projects = vec![ProjectListItem {
                    id: project,
                    name: data.project_name().to_owned(),
                    root: None,
                    created_at: None,
                    order: 0,
                    archived_at: None,
                }];
                composer.status.projects_loaded = true;
                composer.status.roster_authority = RosterAuthority::Loading;
                composer.status.seats.clear();
                let draft = composer.drafts.entry(project).or_insert_with(|| WorkDraft {
                    project: Some(project),
                    ..WorkDraft::default()
                });
                draft.ask = "Fix the bug".to_owned();
                composer.editor.update(cx, |editor, cx| {
                    editor.set_value("Fix the bug".to_owned(), window, cx);
                });
            });
        });

        let loading_reason =
            window.update(|_, cx| composer.read(cx).presentation().send_disabled_reason);
        assert_eq!(loading_reason, None);
        assert_eq!(
            window.update(|_, cx| composer.read(cx).palette_start_reason()),
            None
        );

        window.update(|_, cx| {
            composer.update(cx, |composer, _| {
                composer.status.roster_authority = RosterAuthority::Unknown;
            });
        });
        assert_eq!(
            window.update(|_, cx| composer.read(cx).presentation().send_disabled_reason),
            None
        );
        assert_eq!(
            window.update(|_, cx| composer.read(cx).palette_start_reason()),
            None
        );

        window.update(|_, cx| {
            composer.update(cx, |composer, _| {
                composer.status.roster_authority = RosterAuthority::Authoritative;
            });
        });
        let empty_roster_reason =
            window.update(|_, cx| composer.read(cx).presentation().send_disabled_reason);

        assert_eq!(
            empty_roster_reason.as_deref(),
            Some("No default provider route is configured.")
        );
        assert_eq!(
            window.update(|_, cx| composer.read(cx).palette_start_reason()),
            Some("Check provider sign-in and route settings")
        );

        window.update(|_window, cx| {
            composer.update(cx, |composer, cx| {
                composer.status.roster_authority = RosterAuthority::Loading;
                composer.begin_submit(cx);
                assert!(composer.status.pending.is_some());
                assert!(composer.status.submitting);
                assert_eq!(composer.status.error, None);
            });
        });
    }

    #[gpui::test]
    fn loaded_empty_projects_reject_the_fallback_project_before_submission(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let fallback_project = data.project();
        let (harness, window) = close_test_harness(test_cx, &data);
        let composer = window.update(|_, cx| harness.read(cx).composer.clone());

        window.update(|_, cx| {
            composer.update(cx, |composer, cx| {
                composer.status.selected_project = Some(fallback_project);
                composer.status.projects.clear();
                composer.status.projects_loaded = true;
                assert_eq!(composer.presentation().project_name, "No project");
                composer.drafts.insert(
                    fallback_project,
                    WorkDraft {
                        project: Some(fallback_project),
                        ask: "Write a short note".to_owned(),
                        ..WorkDraft::default()
                    },
                );
                composer.begin_submit(cx);
            });
        });

        window.update(|_, cx| {
            let composer = composer.read(cx);
            assert!(composer.status.pending.is_none());
            assert!(!composer.status.submitting);
            assert_eq!(
                composer.status.error.as_deref(),
                Some("Choose a project before starting work.")
            );
        });
    }

    pub(super) struct ComposerCloseHarness {
        shell: Entity<AppShell>,
        pub(super) composer: Entity<NewWorkComposer>,
    }

    impl Render for ComposerCloseHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(self.shell.clone())
                .child(self.composer.clone())
        }
    }

    pub(super) fn close_test_data() -> (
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

    pub(super) fn close_test_harness<'a>(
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
    fn returning_from_settings_restores_the_open_new_work_draft(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let project = data.project();
        let (harness, window) = close_test_harness(test_cx, &data);

        window.update(|window, cx| {
            let harness = harness.read(cx);
            let shell = harness.shell.clone();
            let composer = harness.composer.clone();
            shell.update(cx, |shell, _| shell.new_work = Some(composer.clone()));
            composer.update(cx, |composer, cx| {
                composer.status.selected_project = Some(project);
                composer.fill_example("Keep this draft", window, cx);
            });
            shell.update(cx, |shell, cx| {
                shell.open_settings_from_interaction(window, cx);
            });
        });
        window.run_until_parked();

        window.update(|window, cx| {
            let harness = harness.read(cx);
            let shell = harness.shell.clone();
            let composer = harness.composer.clone();
            assert!(!composer.read(cx).is_open());
            shell.update(cx, |shell, cx| {
                assert!(shell.return_from_settings(window, cx));
            });
            composer.update(cx, |composer, cx| {
                assert!(composer.is_open());
                assert_eq!(composer.editor.read(cx).value(), "Keep this draft");
                assert_eq!(
                    composer
                        .drafts
                        .get(&project)
                        .map(|draft| draft.ask.as_str()),
                    Some("Keep this draft")
                );
            });
        });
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
    fn example_fills_the_selected_project_draft(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, data) = close_test_data();
        let project = data.project();
        let (harness, window) = close_test_harness(test_cx, &data);
        let composer = window.update(|_, cx| harness.read(cx).composer.clone());

        window.update(|window, cx| {
            composer.update(cx, |composer, cx| {
                composer.status.selected_project = Some(project);
                composer.fill_example("Fix this bug: ", window, cx);
                assert_eq!(composer.editor.read(cx).value(), "Fix this bug: ");
                let draft = composer.drafts.get(&project).expect("selected draft");
                assert_eq!(draft.ask, "Fix this bug: ");
                assert!(draft.command_instruction.is_none());
                assert!(!composer.status.submitting);
            });
        });
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn simulated_dictate_shortcut_does_not_dispatch_new_work_capture() {
        crate::voice_controls::run_capture_fixture_child(
            "shell::runtime_data::bootstrap::new_work::tests::simulated_dictate_shortcut_child",
            "ready",
        );
    }

    #[gpui::test]
    #[ignore = "subprocess helper isolates the process-global voice preview fixture"]
    #[cfg(target_os = "macos")]
    fn simulated_dictate_shortcut_child(test_cx: &mut gpui::TestAppContext) {
        use hull_runtime::{Runtime, Store};

        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| {
            cx.set_global(KeymapState::default());
            cx.set_global(crate::voice_preferences::VoicePreferences {
                hold_to_talk: false,
            });
        });
        let root = tempfile::tempdir().expect("voice keyboard test directory");
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("voice keyboard test executor");
        let project = ProjectId::new();
        let runtime = Runtime::new(
            Store::open(root.path().join("hull.sqlite")).expect("voice keyboard test store"),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .expect("voice keyboard test runtime");
        assert!(!runtime.voice_model_assets_present().unwrap());
        let data = RuntimeProjectData::for_test(
            runtime,
            executor.handle().clone(),
            project,
            "Keyboard preview test",
        );
        let (harness, window) = close_test_harness(test_cx, &data);
        let composer = window.update(|_, cx| harness.read(cx).composer.clone());
        window.update(|window, cx| {
            composer.update(cx, |composer, cx| {
                composer.open_for_project(project, "Keyboard preview test", window, cx);
            });
        });

        window.simulate_keystrokes("cmd-shift-d");
        window.run_until_parked();
        window.update(|_, cx| {
            let composer = harness.read(cx).composer.read(cx);
            assert!(
                composer.voice.attempt > 0,
                "Dictate shortcut reached New Work"
            );
            assert!(matches!(composer.voice.state, VoiceState::Idle));
            assert!(composer.voice.context.is_none());
        });
    }

    #[gpui::test]
    fn model_picker_retry_reopens_picker_without_submitting_work(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);

        let composer = window.update(|_, cx| harness.read(cx).composer.clone());
        window.update(|_, cx| {
            let picker = composer.read(cx).model_picker.clone();
            picker.update(cx, |picker, cx| {
                picker.error =
                    Some("Could not load the saved model selection. Try again.".to_owned());
                cx.notify();
            });
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        let retry = window
            .debug_bounds("composer-retry")
            .expect("picker error exposes a Retry button");
        window.simulate_click(retry.center(), gpui::Modifiers::default());
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });

        window.update(|window, cx| {
            let composer = composer.read(cx);
            assert!(composer.model_picker.read(cx).open);
            assert!(composer.status.pending.is_none());
            let menu = composer
                .model_picker
                .read(cx)
                .menu
                .borrow()
                .clone()
                .expect("Retry reopens the model menu");
            assert!(menu.focus_handle(cx).is_focused(window));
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
        let (routine_focus, schedule_focus, project_focus, seat_focus, model_focus, voice_focus) =
            window.update(|_, cx| {
                let composer = harness.read(cx).composer.clone();
                let composer = composer.read(cx);
                (
                    composer.routine_focus.clone(),
                    composer.schedule_focus.clone(),
                    composer.focus_handles.project.clone(),
                    composer.focus_handles.seat.clone(),
                    composer.focus_handles.model.clone(),
                    composer.focus_handles.voice.clone(),
                )
            });

        window.update(|window, cx| {
            let composer = harness.read(cx).composer.clone();
            composer.update(cx, |composer, cx| {
                composer.editor.update(cx, |editor, cx| {
                    editor.set_value("hi".to_owned(), window, cx);
                });
            });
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
            assert_eq!(window.focused(cx).as_ref(), Some(&model_focus));
        });

        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&routine_focus));
        });

        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&schedule_focus));
        });

        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&voice_focus));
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
    fn tab_on_an_empty_draft_moves_to_project_without_inserting_indentation(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let (editor, project_focus) = window.update(|_, cx| {
            let composer = harness.read(cx).composer.clone();
            let composer = composer.read(cx);
            (
                composer.editor.clone(),
                composer.focus_handles.project.clone(),
            )
        });

        window.simulate_keystrokes("tab");

        window.update(|window, cx| {
            assert!(
                editor.read(cx).value().is_empty(),
                "Tab must not indent the draft"
            );
            assert_eq!(window.focused(cx).as_ref(), Some(&project_focus));
        });
    }

    #[gpui::test]
    fn routine_toggle_space_preserves_the_prompt_and_toggles_mode(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let project = data.project();
        let (harness, window) = close_test_harness(test_cx, &data);
        let (routine_focus, schedule_focus) = window.update(|_, cx| {
            let composer = harness.read(cx).composer.clone();
            let composer = composer.read(cx);
            (
                composer.routine_focus.clone(),
                composer.schedule_focus.clone(),
            )
        });

        window.update(|window, cx| {
            let composer = harness.read(cx).composer.clone();
            composer.update(cx, |composer, cx| {
                composer.status.selected_project = Some(project);
                composer.status.projects_loaded = true;
                let draft = composer.drafts.entry(project).or_insert_with(|| WorkDraft {
                    project: Some(project),
                    ..WorkDraft::default()
                });
                draft.ask = "Review support tickets monthly".to_owned();
                composer.editor.update(cx, |editor, cx| {
                    editor.set_value("Review support tickets monthly".to_owned(), window, cx);
                });
                composer.focus_editor(window, cx);
            });
        });

        window.update(|_, cx| {
            let composer = harness.read(cx).composer.read(cx);
            let draft = composer.drafts.get(&project).expect("project draft exists");
            assert!(!draft.routine_intent);
        });

        for _ in 0..5 {
            window.simulate_keystrokes("tab");
        }
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&schedule_focus));
        });
        window.simulate_keystrokes("enter");
        window.update(|_, cx| {
            let composer = harness.read(cx).composer.read(cx);
            let draft = composer.drafts.get(&project).expect("project draft exists");
            assert!(draft.routine_intent);
        });

        window.simulate_keystrokes("shift-tab");
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&routine_focus));
        });
        window.simulate_keystrokes("space");
        window.update(|_, cx| {
            let composer = harness.read(cx).composer.read(cx);
            let draft = composer.drafts.get(&project).expect("project draft exists");
            assert!(!draft.routine_intent);
            assert_eq!(draft.ask, "Review support tickets monthly");
        });

        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&schedule_focus));
        });
        window.simulate_keystrokes("space");
        window.update(|_, cx| {
            let composer = harness.read(cx).composer.read(cx);
            let draft = composer.drafts.get(&project).expect("project draft exists");
            assert_eq!(draft.ask, "Review support tickets monthly");
            assert!(draft.routine_intent);
        });
    }

    #[gpui::test]
    fn shift_tab_reaches_external_close_and_tab_returns_to_editor(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let (editor_focus, close_focus) = window.update(|_, cx| {
            let composer = harness.read(cx).composer.clone();
            let composer = composer.read(cx);
            (
                composer.editor.read(cx).focus_handle(cx),
                composer.focus_handles.close.clone(),
            )
        });
        window.simulate_input("hi");
        window.simulate_keystrokes("shift-tab");
        window.update(|window, cx| {
            assert_eq!(window.focused(cx).as_ref(), Some(&close_focus));
            assert!(!editor_focus.contains_focused(window, cx));
        });

        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            assert!(editor_focus.contains_focused(window, cx));
            assert_ne!(window.focused(cx).as_ref(), Some(&close_focus));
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
                composer.complete_start(
                    Ok(WorkStartOutcome::Started(StartedRun {
                        project: ProjectId::new(),
                        task,
                        owner: SeatId::new(),
                        run: RunId::new(),
                        attempt: AttemptId::new(),
                        tool_activity: None,
                        provisional,
                        completion,
                    })),
                    ProjectId::new(),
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
    fn work_input_preserves_plain_text_and_bounds_title() {
        let ask = format!("{}\nsecond line", "a".repeat(120));
        let draft = WorkDraft {
            project: Some(ProjectId::new()),
            ask: ask.clone(),
            seat: None,
            command_instruction: None,
            ..WorkDraft::default()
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
}
