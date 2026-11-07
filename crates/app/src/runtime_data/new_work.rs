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
    Context, Entity, FocusHandle, Focusable, MouseButton, Render, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::input::{InputEvent, TextareaState};
#[cfg(test)]
use hull_core::{AttemptId, ContentBlock, RunId, TaskId};
#[cfg(target_os = "macos")]
use hull_core::{DraftRevision, VoiceTargetId};
use hull_core::{ProjectId, SeatId};
use hull_runtime::ProjectListItem;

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
    theme::{COMPOSER_MAX_WIDTH, TITLE_SIZE, Theme},
};

const PROJECT_PAGE_SIZE: usize = 500;
const MAX_TITLE_CHARS: usize = 96;
const MODEL_ROUTE_UNAVAILABLE_MESSAGE: &str =
    "This model route is unavailable. Sign in or choose another model.";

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

    pub(crate) fn toggle_routine(&mut self, cx: &mut Context<Self>) {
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
        draft.routine_intent = !draft.routine_intent;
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
        (!draft.routine_intent && self.model_picker_seat().is_none())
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
        let default_route = self.data.default_route_presentation();
        let seat_label = draft
            .seat
            .and_then(|seat| self.status.seats.iter().find(|item| item.seat == seat))
            .map_or_else(|| "Auto".to_owned(), |seat| seat.display_name.clone());
        let send_disabled_reason = if !draft.routine_intent && self.model_picker_seat().is_none() {
            // Existing seats resolve their saved selection at Runtime admission.
            // Only a newly created seat necessarily uses the host default.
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
        self.editor.update(cx, |editor, cx| {
            editor.set_value(command_text, window, cx);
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

    fn model_picker_seat(&self) -> Option<SeatId> {
        let project = self.status.selected_project?;
        let selected = self.drafts.get(&project).and_then(|draft| draft.seat);
        selected
            .filter(|seat| self.status.seats.iter().any(|item| item.seat == *seat))
            // Auto's final owner is chosen by Store at admission. This first roster seat is only
            // the model picker's display context, never a work-start eligibility decision.
            .or_else(|| self.status.seats.first().map(|seat| seat.seat))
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
                    let ask = (*example).to_owned();
                    Rc::new(cx.listener(move |this, _, window, cx| {
                        this.fill_example(&ask, window, cx);
                    })) as crate::composer_pill::Listener
                })
                .collect(),
            project: Some(Rc::new(
                cx.listener(|this, _, window, cx| this.next_project(window, cx)),
            )),
            seat: Some(Rc::new(cx.listener(|this, _, _, cx| this.cycle_seat(cx)))),
            model: None,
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
            schedule: None,
            schedule_key: None,
            routine: Some(Rc::new(
                cx.listener(|this, _, _, cx| this.toggle_routine(cx)),
            )),
            routine_key: Some(Rc::new(
                cx.listener(|this, _, _, cx| this.toggle_routine(cx)),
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
}

fn model_status(picker: &model_picker::ModelPicker) -> Option<String> {
    match picker.chip_state() {
        ModelChipState::Loading => Some(
            picker
                .status
                .clone()
                .unwrap_or_else(|| "Loading saved model selection…".to_owned()),
        ),
        ModelChipState::Unavailable => Some("The saved model route is unavailable.".to_owned()),
        ModelChipState::Ready => picker.notice(),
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
        let seat = self.model_picker_seat();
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
        let model_status = model_status(model_picker);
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
            show_schedule: false,
            show_routine: true,
            routine_selected: self
                .status
                .selected_project
                .and_then(|project| self.drafts.get(&project))
                .is_some_and(|draft| draft.routine_intent),
            seat: Some(presentation.seat_label),
            model: model_picker.label(),
            model_chip_state,
            model_status,
            reserve_model_status_line: true,
            model_choices: model_picker.choices(),
            model_menu_open: model_picker.open,
            model_menu: model_picker.menu.clone(),
            model_menu_status: model_menu_status(model_picker),
            recovery_notice: None,
            error: model_picker.error.clone().or(presentation.error),
            notice: self.status.routine_notice.clone(),
            send_disabled_reason: model_picker
                .submission_blocker()
                .or_else(|| model_picker.first_load_blocker())
                .map(str::to_owned)
                .or(presentation.send_disabled_reason),
            progress: presentation.progress,
            sending: self.status.submitting,
            model_picker_enabled: true,
            theme,
            schedule_focus: self.routine_focus.clone(),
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
#[path = "new_work/tests.rs"]
mod tests;
