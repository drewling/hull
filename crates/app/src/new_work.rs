//! New Work composer: durable, project-scoped ad-hoc work entry.
mod command;
mod input;
mod presentation;
#[cfg(test)]
mod project_selection_tests;
use crate::theme::ActiveHullTheme as _;
mod read;
#[cfg(test)]
use crate::keymap::ActionId;
#[cfg(test)]
use command::work_input;
#[cfg(test)]
use command::work_start_plan;
use input::matches_start_work_press_enter;

use std::collections::BTreeMap;

use gpui::{
    Context, Entity, FocusHandle, Focusable, MouseButton, Render, StatefulInteractiveElement,
    Subscription, Window, div, prelude::*, px,
};
use gpui_component::input::{InputEvent, Position, TextareaState};
use hull_core::ProjectListItem;
#[cfg(test)]
use hull_core::{AttemptId, ContentBlock, RunId, TaskId};
use hull_core::{ProjectId, SeatId};

use crate::{
    composer_pill::{
        Composer, ComposerConfig, ComposerEvent, ComposerFocusMode, ComposerRecoveryNotice,
        ComposerStatus as PillStatus, NEW_WORK_EXAMPLES,
    },
    dictation::Dictation,
    keymap::KeymapState,
    runtime_data::{RuntimeProjectData, StartedRun, WorkStartPlan},
    theme::{COMPOSER_MAX_WIDTH, TITLE_SIZE, spacing},
};

const PROJECT_PAGE_SIZE: usize = 500;
const MAX_TITLE_CHARS: usize = 96;
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct WorkDraft {
    pub project: Option<ProjectId>,
    pub ask: String,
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

#[derive(Default)]
struct ComposerStatus {
    projects: Vec<ProjectListItem>,
    selected_project: Option<ProjectId>,
    seat_selection: Option<crate::runtime_data::ProjectSelection>,
    seats: Vec<hull_core::SeatView>,
    projects_loaded: bool,
    roster_authority: RosterAuthority,
    error: Option<String>,
    pending: Option<WorkStartPlan>,
    started_work: Option<StartedWork>,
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
    error: Option<String>,
    send_disabled_reason: Option<String>,
    recovery_notice: Option<ComposerRecoveryNotice>,
    progress: Option<String>,
}

pub(crate) struct NewWorkClosed;

impl gpui::EventEmitter<NewWorkClosed> for NewWorkComposer {}

pub(crate) struct NewWorkComposer {
    data: RuntimeProjectData,
    editor: Entity<TextareaState>,
    window_handle: gpui::AnyWindowHandle,
    focus_group: FocusHandle,
    pill: Entity<Composer>,
    _pill_subscription: Subscription,
    _editor_subscription: Subscription,
    status: ComposerStatus,
    open: bool,
    submit_attempted: bool,
    drafts: BTreeMap<ProjectId, WorkDraft>,
}

impl NewWorkComposer {
    fn dictation(&self, cx: &gpui::App) -> Option<Entity<Dictation>> {
        self.pill.read(cx).dictation().cloned()
    }

    fn dictation_active(&self, cx: &gpui::App) -> bool {
        self.dictation(cx)
            .is_some_and(|dictation| dictation.read(cx).is_active(cx))
    }

    fn cancel_dictation(&self, cx: &mut Context<Self>) {
        if let Some(dictation) = self.dictation(cx) {
            dictation.update(cx, |dictation, cx| dictation.cancel(cx));
        }
    }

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
        if self.dictation_active(cx) {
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
        (!draft.routine_intent && self.status.roster_authority == RosterAuthority::Authoritative)
            .then(|| self.data.default_route_presentation().disabled_reason)
            .flatten()
            .map(|_| "Check provider settings")
    }

    pub(crate) fn start_from_palette(&mut self, cx: &mut Context<Self>) {
        self.begin_submit(cx);
    }

    pub(crate) fn new(
        data: RuntimeProjectData,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(data, window, cx, true)
    }

    #[cfg(test)]
    pub(crate) fn new_closed_for_test(
        data: RuntimeProjectData,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(data, window, cx, false)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keeps composer entity, event subscription, and initial state setup together."
    )]
    fn build(
        data: RuntimeProjectData,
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
                    if let Some(dictation) = this.dictation(cx) {
                        dictation.update(cx, |dictation, cx| dictation.editor_changed(cx));
                    }
                    cx.notify();
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        let dictation = cx.new(|cx| Dictation::new(editor.clone(), &data, window, cx));
        let pill = cx.new(|cx| {
            Composer::new(
                ComposerConfig {
                    id_prefix: "new-work",
                    title: Some("New work"),
                    show_examples: true,
                    input_size: TITLE_SIZE,
                    send_label: "Send work",
                    empty_send_label: "Send work unavailable: Write a task to start",
                    max_width: COMPOSER_MAX_WIDTH,
                    show_routine: true,
                    show_schedule: true,
                    retry_button: true,
                    show_model_chip: false,
                    provider_sign_in: false,
                    reserve_model_status_line: true,
                    focus_mode: ComposerFocusMode::Modal,
                },
                editor.clone(),
                Some(dictation),
                cx,
            )
        });
        let pill_subscription = cx.subscribe_in(&pill, window, Self::on_pill_event);
        let mut composer = Self {
            data,
            editor,
            window_handle: window.window_handle(),
            focus_group: cx.focus_handle(),
            pill,
            _pill_subscription: pill_subscription,
            _editor_subscription: subscription,
            status: ComposerStatus::default(),
            open: false,
            submit_attempted: false,
            drafts: BTreeMap::new(),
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

    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        self.cancel_dictation(cx);
        let was_open = std::mem::replace(&mut self.open, false);
        self.status.error = None;
        if was_open {
            cx.emit(NewWorkClosed);
        }
        cx.notify();
    }

    pub(crate) fn resume_after_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        let needs_recovery = self.presentation().recovery_notice.is_some();
        self.sync_pill(cx);
        if needs_recovery {
            cx.on_next_frame(window, |this, window, cx| {
                let focus = this
                    .pill
                    .read(cx)
                    .focus_handles()
                    .recovery_actions
                    .first()
                    .cloned();
                if let Some(focus) = focus {
                    focus.focus(window, cx);
                } else {
                    this.editor.read(cx).focus_handle(cx).focus(window, cx);
                }
            });
        } else {
            self.editor.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn take_started_work(&mut self) -> Option<StartedWork> {
        self.status.started_work.take()
    }

    pub(crate) fn take_queued_routine(&mut self) -> Option<QueuedRoutineIntent> {
        self.status.queued_routine.take()
    }

    pub(crate) fn take_routine_notice(&mut self) -> Option<String> {
        self.status.routine_notice.take()
    }

    fn on_pill_event(
        &mut self,
        _: &Entity<Composer>,
        event: &ComposerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ComposerEvent::Close => self.close(cx),
            ComposerEvent::Example(index) => {
                self.fill_example(NEW_WORK_EXAMPLES[*index].1, window, cx);
            }
            ComposerEvent::Project => self.next_project(window, cx),
            ComposerEvent::RoutineIntent(schedule) => self.set_routine_intent(*schedule, cx),
            ComposerEvent::Send => self.begin_submit(cx),
            ComposerEvent::Retry => {
                if let Some(input) = self.status.pending.clone() {
                    self.submit(input, cx);
                }
            }
            ComposerEvent::RecoveryAction(0) => {
                window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[gpui::test]
    #[expect(
        clippy::too_many_lines,
        reason = "Exercises recovery across loading, unknown, empty and populated rosters."
    )]
    fn missing_default_route_reason_waits_for_authoritative_roster(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(crate::theme::init_test_app);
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
                    root: "/project".into(),
                    created_at: hull_core::Timestamp::now(),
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
        let presentation = window.update(|_, cx| composer.read(cx).presentation());
        assert_eq!(
            presentation.send_disabled_reason.as_deref(),
            Some("Connect a provider first")
        );
        let notice = presentation.recovery_notice.expect("provider recovery");
        assert_eq!(notice.message, "Connect a provider to start work.");
        assert_eq!(notice.action_label, "Connect");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let snapshots = gpui_kit::base::test_support::snapshots(window);
            assert!(snapshots.iter().any(|item| item.label() == Some("Connect")));
            assert!(
                !snapshots
                    .iter()
                    .filter_map(|item| item.label())
                    .any(|label| label.starts_with("Seat ·") || label == "No model")
            );
        });
        assert_eq!(
            window.update(|_, cx| composer.read(cx).palette_start_reason()),
            Some("Check provider settings")
        );

        window.update(|_, cx| {
            composer.update(cx, |composer, cx| {
                composer.status.seats =
                    crate::view_model::fixture_snapshot(crate::view_model::CaptureState::Populated)
                        .seats;
                assert!(!composer.status.seats.is_empty());
                let presentation = composer.presentation();
                assert_eq!(
                    presentation.recovery_notice.unwrap().message,
                    "Connect a provider to start work."
                );
                assert_eq!(
                    presentation.send_disabled_reason.as_deref(),
                    Some("Connect a provider first")
                );
                assert_eq!(
                    composer.palette_start_reason(),
                    Some("Check provider settings")
                );
                composer.begin_submit(cx);
                assert!(!composer.status.submitting);
                assert!(composer.status.pending.is_none());
            });
        });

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
        test_cx.update(crate::theme::init_test_app);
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

    use crate::shell::AppShell;

    pub(super) struct ComposerCloseHarness {
        shell: Entity<AppShell>,
        pub(super) composer: Entity<NewWorkComposer>,
    }

    impl Render for ComposerCloseHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let shell_owns_composer = self.shell.read(cx).new_work.is_some();
            div()
                .size_full()
                .child(self.shell.clone())
                .when(!shell_owns_composer, |view| {
                    view.child(self.composer.clone())
                })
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
        // The mic only joins the tab order when the dictation model is installed.
        let model = root.path().join("artifacts/voice/parakeet-v3-int8");
        std::fs::create_dir_all(&model).expect("model directory");
        for name in [
            "encoder.int8.onnx",
            "decoder.int8.onnx",
            "joiner.int8.onnx",
            "tokens.txt",
        ] {
            std::fs::write(model.join(name), b"fake").expect("model file");
        }
        let data = RuntimeProjectData::for_test_with_data_dir(
            runtime,
            executor.handle().clone(),
            project,
            "Focus test",
            root.path().to_path_buf(),
        );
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
                        shell_path: None,
                        inherited_shell_environment: Vec::new(),
                        fixture: Some(crate::view_model::fixture_snapshot(
                            crate::view_model::CaptureState::NoSeats,
                        )),
                    },
                )
            });
            let composer = cx.new(|cx| {
                let mut composer = NewWorkComposer::new_closed_for_test(data.clone(), window, cx);
                composer.open = true;
                composer.focus_editor(window, cx);
                composer
            });
            shell.update(cx, |_, cx| {
                cx.subscribe_in(
                    &composer,
                    window,
                    |shell, _, _: &NewWorkClosed, window, cx| {
                        shell.restore_focus_after_new_work(window, cx);
                    },
                )
                .detach();
            });
            ComposerCloseHarness { shell, composer }
        })
    }

    #[gpui::test]
    #[expect(
        clippy::too_many_lines,
        reason = "Exercises missing-default recovery through the mounted Settings round trip."
    )]
    fn saved_metadata_without_a_default_opens_settings_with_honest_recovery(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(crate::theme::init_test_app);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let root = tempfile::tempdir().expect("scratch data");
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("executor");
        let runtime = hull_runtime::Runtime::new(
            hull_runtime::Store::open(root.path().join("hull.sqlite")).expect("store"),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .expect("runtime");
        runtime
            .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
                route_summaries: vec![hull_runtime::ConfiguredRouteSummary {
                    id: hull_runtime::RouteId::from("saved-profile"),
                    provider_id: "saved-provider".into(),
                    credential_route: None,
                    model: "saved-model".into(),
                    provider_name: "OpenAI",
                    oauth_provider: None,
                    has_credential_metadata: true,
                }],
                ..Default::default()
            })
            .expect("route metadata");
        let project = ProjectId::new();
        let data = RuntimeProjectData::for_test_with_data_dir(
            runtime,
            executor.handle().clone(),
            project,
            "Project",
            root.path().to_path_buf(),
        );
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| {
            let shell = harness.read(cx).shell.clone();
            let composer = harness.read(cx).composer.clone();
            shell.update(cx, |shell, _| shell.new_work = Some(composer.clone()));
            composer.update(cx, |composer, cx| {
                composer.status.selected_project = Some(project);
                composer.status.roster_authority = RosterAuthority::Authoritative;
                composer.fill_example("Keep this draft", window, cx);
                let notice = composer
                    .presentation()
                    .recovery_notice
                    .expect("recovery notice");
                assert_eq!(
                    notice.message,
                    "No provider is selected for new work. Open Settings to reconnect a provider."
                );
                assert_eq!(notice.action_label, "Open Settings");
            });
            window.draw(cx).clear(cx);
        });
        let action = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Open Settings"))
                .expect("recovery action")
                .bounds()
        });
        window.simulate_click(action.center(), gpui::Modifiers::default());
        window.run_until_parked();
        window.update(|window, cx| {
            let shell = harness.read(cx).shell.clone();
            let composer = harness.read(cx).composer.clone();
            assert!(!composer.read(cx).is_open());
            shell.update(cx, |shell, cx| {
                assert!(shell.return_from_settings(window, cx))
            });
            assert_eq!(composer.read(cx).editor.read(cx).value(), "Keep this draft");
        });
    }

    #[gpui::test]
    fn returning_from_settings_restores_the_open_new_work_draft(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(crate::theme::init_test_app);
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
                composer.status.roster_authority = RosterAuthority::Authoritative;
                composer.status.seats.clear();
                composer.fill_example("Keep this draft", window, cx);
            });
            window.draw(cx).clear(cx);
        });
        let recovery = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Connect"))
                .expect("provider recovery action")
                .bounds()
        });
        window.simulate_click(recovery.center(), gpui::Modifiers::default());
        window.run_until_parked();
        window.update(|window, cx| {
            let harness = harness.read(cx);
            let shell = harness.shell.clone();
            let composer = harness.composer.clone();
            assert!(!composer.read(cx).is_open());
            shell.update(cx, |shell, cx| {
                assert!(shell.return_from_settings(window, cx));
            });
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            composer.update(cx, |composer, cx| {
                assert!(composer.is_open());
                assert_eq!(composer.editor.read(cx).value(), "Keep this draft");
                assert!(composer.pill.read(cx).recovery_action_focused(window));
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
        test_cx.update(crate::theme::init_test_app);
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
        test_cx.update(crate::theme::init_test_app);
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

    #[gpui::test]
    #[cfg(feature = "offscreen-capture")]
    fn simulated_dictate_shortcut_does_not_start_microphone(test_cx: &mut gpui::TestAppContext) {
        use hull_runtime::{Runtime, Store};

        test_cx.executor().allow_parking();
        test_cx.update(crate::theme::init_test_app);
        let root = tempfile::tempdir().expect("voice keyboard test directory");
        let mut preferences = crate::voice_preferences::VoicePreferences::load(Some(root.path()));
        preferences.set_hold_to_talk(false).unwrap();
        test_cx.update(|cx| {
            cx.set_global(KeymapState::default());
            cx.set_global(preferences);
        });
        test_cx.update(|cx| {
            cx.set_global(crate::offscreen_capture::CaptureScenario {
                voice: Some(crate::voice_controls::VoiceControlState::Ready),
                ..Default::default()
            })
        });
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
        let data = RuntimeProjectData::for_test_with_data_dir(
            runtime,
            executor.handle().clone(),
            project,
            "Keyboard preview test",
            root.path().to_path_buf(),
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
            let dictation = harness
                .read(cx)
                .composer
                .read(cx)
                .dictation(cx)
                .expect("New Work dictates");
            assert!(!dictation.read(cx).is_active(cx));
            assert!(dictation.read(cx).message().is_none());
        });
    }

    #[gpui::test]
    fn tab_traverses_composer_controls_and_escape_restores_shell_focus(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(crate::theme::init_test_app);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let (routine_focus, schedule_focus, project_focus, voice_focus) = window.update(|_, cx| {
            let composer = harness.read(cx).composer.clone();
            let composer = composer.read(cx);
            (
                composer.pill.read(cx).focus_handles().routine.clone(),
                composer.pill.read(cx).focus_handles().schedule.clone(),
                composer.pill.read(cx).focus_handles().project.clone(),
                composer.pill.read(cx).focus_handles().voice.clone(),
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
    fn delayed_voice_error_does_not_move_provider_recovery(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(crate::theme::init_test_app);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let project = data.project();
        let (harness, window) = close_test_harness(test_cx, &data);
        let bounds = |window: &mut gpui::Window, cx: &mut gpui::App| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|item| item.label() == Some("Connect"))
                .expect("provider recovery")
                .bounds()
        };
        let before = window.update(|window, cx| {
            let composer = harness.read(cx).composer.clone();
            composer.update(cx, |composer, _| {
                composer.status.selected_project = Some(project);
                composer.status.roster_authority = RosterAuthority::Authoritative;
            });
            bounds(window, cx)
        });
        let after = window.update(|window, cx| {
            harness.read(cx).composer.clone().update(cx, |composer, _| {
                composer.status.error =
                    Some(crate::voice_controls::MODEL_MISSING_MESSAGE.to_owned());
            });
            bounds(window, cx)
        });
        assert_eq!(before, after);
    }

    #[gpui::test]
    fn tab_from_close_reaches_provider_recovery(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(crate::theme::init_test_app);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let project = data.project();
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| {
            let composer = harness.read(cx).composer.clone();
            composer.update(cx, |composer, cx| {
                composer.status.selected_project = Some(project);
                composer.status.roster_authority = RosterAuthority::Authoritative;
                composer.sync_pill(cx);
            });
            window.draw(cx).clear(cx);
            let close = composer
                .read(cx)
                .pill
                .read(cx)
                .focus_handles()
                .close
                .clone();
            close.focus(window, cx);
        });
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            assert!(
                harness
                    .read(cx)
                    .composer
                    .read(cx)
                    .pill
                    .read(cx)
                    .recovery_action_focused(window)
            );
        });
    }

    #[gpui::test]
    fn tab_on_an_empty_draft_moves_to_project_without_inserting_indentation(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(crate::theme::init_test_app);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let (editor, project_focus) = window.update(|_, cx| {
            let composer = harness.read(cx).composer.clone();
            let composer = composer.read(cx);
            (
                composer.editor.clone(),
                composer.pill.read(cx).focus_handles().project.clone(),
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
        test_cx.update(crate::theme::init_test_app);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let project = data.project();
        let (harness, window) = close_test_harness(test_cx, &data);
        let (routine_focus, schedule_focus) = window.update(|_, cx| {
            let composer = harness.read(cx).composer.clone();
            let composer = composer.read(cx);
            (
                composer.pill.read(cx).focus_handles().routine.clone(),
                composer.pill.read(cx).focus_handles().schedule.clone(),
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

        for _ in 0..3 {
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
        test_cx.update(crate::theme::init_test_app);
        test_cx.update(|cx| cx.set_global(KeymapState::default()));
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let (editor_focus, close_focus) = window.update(|_, cx| {
            let composer = harness.read(cx).composer.clone();
            let composer = composer.read(cx);
            (
                composer.editor.read(cx).focus_handle(cx),
                composer.pill.read(cx).focus_handles().close.clone(),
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
        test_cx.update(crate::theme::init_test_app);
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
        test_cx.update(crate::theme::init_test_app);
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
        test_cx.update(crate::theme::init_test_app);
        let (_root, _executor, data) = close_test_data();
        let (harness, window) = close_test_harness(test_cx, &data);

        window.update(|_, cx| {
            let composer = harness.read(cx).composer.clone();
            composer.update(cx, |composer, cx| {
                let task = TaskId::new();
                let (provisional_tx, provisional) = tokio::sync::broadcast::channel(1);
                drop(provisional_tx);
                let (_completion_tx, completion) = tokio::sync::oneshot::channel();
                composer.complete_start(
                    Ok(StartedRun {
                        project: Some(ProjectId::new()),
                        task: Some(task),
                        owner: SeatId::new(),
                        run: RunId::new(),
                        attempt: AttemptId::FIRST,
                        tool_activity: None,
                        provisional,
                        completion,
                    }),
                    task,
                    "Focus test".to_owned(),
                    cx,
                );
            });
        });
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
    fn clicking_outside_composer_closes_it_and_restores_shell_focus(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(crate::theme::init_test_app);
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
        let unavailable = Some("Couldn't start this. No seat can take it right now.".to_owned());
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
        assert!(
            plan.explicit_seat.is_none(),
            "work uses automatic seat admission"
        );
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
        test_cx.update(crate::theme::init_test_app);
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
