//! Composed seat detail surface, independent of shell navigation.

mod attachment;
pub(crate) use attachment::{
    AttachmentFailure, attachment_prompt_options, failure_message, pasted_attachments,
    read_attachments,
};
mod command_suggestions;
mod effort;
pub(crate) mod file_preview;
mod glide;
mod terminal;
pub(crate) use command_suggestions::command_footer_bindings;
pub(crate) use terminal::{TerminalExited, TerminalTabs, terminal_bindings};
mod header;
mod instructions;
mod presentation;
mod provider_recovery;
mod pull_request;
mod queued;
mod send;
mod team_tiles;
pub(crate) use send::ResultFollowUp;
pub(crate) use team_tiles::{SelectSeat, TeamTiles, TilesLeft, team_tile_bindings};
pub(crate) mod welcome;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
};

use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Task, Window, prelude::*,
};
use gpui_component::input::{InputEvent, TextareaState};
use hull_core::{RunId, RunState, SeatView as RuntimeSeatView, ViewError};

use crate::{
    composer_pill::{Composer, ComposerConfig, Listener},
    dictation::Dictation,
    runtime_data::{PendingAttachment, RuntimeHostData, RuntimeProjectData},
};

gpui::actions!(hull_seat, [OpenSkillsSettings, OpenProviderSettings]);

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = hull_seat, no_json)]
pub(crate) struct OpenProviderModelSettings {
    pub route: String,
    pub model: String,
}

const MAX_FAILED_DRAFTS: usize = 8;
const DRAFT_LOAD_ERROR: &str = "Couldn't load the saved draft. The composer started empty.";
const DRAFT_SAVE_ERROR: &str =
    "Couldn't save this draft. Copy it before leaving this chat or closing Hull.";

type PendingDraftKey = (PathBuf, hull_core::SeatId);
static PENDING_DRAFTS: Mutex<
    Option<HashMap<PendingDraftKey, crate::voice_preferences::SeatComposerDraft>>,
> = Mutex::new(None);
static DRAFT_WRITES: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

fn draft_write_lock() -> &'static tokio::sync::Mutex<()> {
    DRAFT_WRITES.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn pending_drafts() -> MutexGuard<
    'static,
    Option<HashMap<PendingDraftKey, crate::voice_preferences::SeatComposerDraft>>,
> {
    PENDING_DRAFTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub(crate) async fn flush_queued_drafts(data: &RuntimeHostData) -> Result<(), String> {
    let _write = draft_write_lock().lock().await;
    let Some(data_dir) = data.data_dir().map(Path::to_path_buf) else {
        return Ok(());
    };
    let queued = pending_drafts()
        .as_ref()
        .map(|pending| {
            pending
                .iter()
                .filter(|((path, _), _)| path == &data_dir)
                .map(|(key, draft)| (key.clone(), draft.clone()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for (key, draft) in queued {
        if let Err(error) = data
            .save_composer_draft(
                key.1,
                hull_store::ComposerDraft {
                    text: draft.text.clone(),
                    schedule: draft.schedule,
                    token: draft.token,
                },
            )
            .await
        {
            pending_drafts()
                .get_or_insert_with(HashMap::new)
                .entry(key)
                .or_insert(draft);
            return Err(error);
        }
        if pending_drafts()
            .as_ref()
            .and_then(|pending| pending.get(&key))
            == Some(&draft)
        {
            pending_drafts().as_mut().unwrap().remove(&key);
        }
    }
    Ok(())
}

pub(crate) fn drafts_saved(data: &RuntimeHostData) -> bool {
    let Some(data_dir) = data.data_dir() else {
        return true;
    };
    pending_drafts()
        .as_ref()
        .is_none_or(|pending| pending.keys().all(|(path, _)| path != data_dir))
}

fn load_seat_composer_draft(
    preferences_path: &Path,
    data: &RuntimeHostData,
    target: SeatViewTarget,
) -> (crate::voice_preferences::SeatComposerDraft, Option<String>) {
    let (mut draft, error) = match crate::voice_preferences::load_seat_composer_draft(
        preferences_path,
        data.data_dir(),
        target.project,
        target.seat,
    ) {
        Ok(draft) => (draft.unwrap_or_default(), None),
        Err(error) => {
            tracing::warn!(%error, project = ?target.project, seat = %target.seat, "failed to load seat composer draft");
            (
                crate::voice_preferences::SeatComposerDraft::default(),
                Some(DRAFT_LOAD_ERROR.to_owned()),
            )
        }
    };
    if let Some(schedule) = data
        .composer_attachments()
        .schedule(target.project, target.seat)
    {
        draft.schedule = schedule;
    }
    (draft, error)
}

pub(crate) fn composer_config(show_model_chip: bool) -> ComposerConfig {
    ComposerConfig {
        id_prefix: "seat-chat",
        send_label: "Send message",
        empty_send_label: "Send message unavailable: Write a message",
        max_width: crate::components::CHAT_COLUMN_MAX_WIDTH,
        show_routine: false,
        show_schedule: false,
        show_model_chip,
        provider_sign_in: false,
    }
}

/// How a running turn is ended: Stop also drops a project seat's waiting messages; Interrupt
/// ends only the turn so the queue carries on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StopKind {
    Stop,
    Interrupt,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct SeatViewTarget {
    pub project: Option<hull_core::ProjectId>,
    pub seat: hull_core::SeatId,
}

impl SeatViewTarget {
    pub(crate) fn is_valid(self, hull_seat: hull_core::SeatId) -> bool {
        self.project.is_none() == (self.seat == hull_seat)
    }
}

#[derive(Clone)]
struct PendingSentDraft {
    target: SeatViewTarget,
    run: RunId,
    content: gpui_component::input::InputContent,
    attachments: Vec<Arc<PendingAttachment>>,
    schedule: bool,
    previous_failures: Vec<RunId>,
}

pub(crate) enum SeatViewEvent {
    OpenFolder,
    FileBrowserVisibilityChanged,
    /// A handoff row asked to open its recipient at the prompt it created.
    OpenSeat {
        project: Option<hull_core::ProjectId>,
        seat: hull_core::SeatId,
        task: Option<hull_core::TaskId>,
    },
    /// Return to the chat whose handoff opened this one.
    Back,
    /// The seat's Terminal opened; the app shell keeps its tabs while Hull runs.
    TerminalOpened(gpui::Entity<TerminalTabs>),
    /// Close terminal ended the seat's terminals.
    TerminalClosed,
    /// The header asked to switch between this chat and the tiled team chats.
    ToggleTeamChats,
}

impl EventEmitter<SeatViewEvent> for SeatView {}

pub(crate) struct SeatView {
    show_open_folder: bool,
    loaded_project_count: Option<usize>,
    data: RuntimeHostData,
    project_seat: Option<(RuntimeProjectData, RuntimeSeatView)>,
    current_run: Result<Option<RunId>, ViewError>,
    stream_run: Option<RunId>,
    run_change_task: Option<Task<()>>,
    run_state_task: Option<Task<()>>,
    refresh_project_home: Option<Listener>,
    target: SeatViewTarget,
    header_details: header::HeaderDetails,
    overflow_focus: FocusHandle,
    message_task: Option<Task<()>>,
    attachment_task: Option<Task<()>>,
    effort_task: Option<Task<()>>,
    effort_retry: Option<std::rc::Rc<effort::EffortSaveFailure>>,
    effort_save_owner: std::rc::Rc<()>,
    file_mention_task: Option<Task<()>>,
    project_files: Option<Result<std::rc::Rc<hull_runtime::ProjectFileSuggestions>, String>>,
    command_task: Option<Task<()>>,
    command_registry: Option<
        Result<hull_runtime::commands::CommandRegistry, command_suggestions::CommandDiscoveryError>,
    >,
    command_dismissed: Option<String>,
    command_error_dismissed: Option<std::rc::Rc<()>>,
    command_enter_pending: bool,
    command_selected_index: Option<usize>,
    command_scroll: gpui::ScrollHandle,
    command_fallback: (gpui::ScrollHandle, std::rc::Rc<std::cell::Cell<bool>>),
    command_fallback_was_active: std::cell::Cell<bool>,
    command_reveal_pending: std::rc::Rc<std::cell::Cell<bool>>,
    command_row_focus:
        std::cell::RefCell<std::collections::HashMap<usize, command_suggestions::CommandRowFocus>>,
    command_footer_focus: FocusHandle,
    command_footer_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    welcome_scroll: gpui::ScrollHandle,
    /// Where the composer sat on the welcome screen and where it docks, so it can glide between
    /// them when the first send leaves the welcome and when clearing the chat returns to it.
    welcome_composer_top: std::rc::Rc<std::cell::Cell<Option<gpui::Pixels>>>,
    docked_composer_top: std::rc::Rc<std::cell::Cell<Option<gpui::Pixels>>>,
    was_welcome: bool,
    /// The running glide: which one it is (a new one replays), where it starts and whether it has
    /// finished. A finished glide is never drawn again, so returning to the chat shows it docked.
    composer_glide: Option<(usize, gpui::Pixels, std::rc::Rc<std::cell::Cell<bool>>)>,
    glides: usize,
    welcome_example_focus: [(FocusHandle, std::rc::Rc<std::cell::Cell<bool>>); 3],
    transcript: Entity<crate::transcript::TranscriptView>,
    /// The project's seat chats, shown in place of this seat's transcript while tiled.
    team_tiles: Option<Entity<TeamTiles>>,
    pub(crate) file_preview: Entity<file_preview::FilePreview>,
    _file_preview_subscriptions: [Subscription; 2],
    terminal: Option<terminal::TerminalPanel>,
    terminal_task: Option<Task<()>>,
    _transcript_subscription: Subscription,
    context_usage: crate::transcript::ContextUsage,
    todo_view: Option<Entity<crate::seat_todo_view::SeatTodoView>>,
    todo_subscription: Option<Subscription>,
    todo_open: bool,
    todo_popup_focus: Option<gpui::WeakFocusHandle>,
    editor: Entity<TextareaState>,
    draft_preferences_path: PathBuf,
    draft_write_running: bool,
    draft_edit_generation: u64,
    restoring_draft: Option<String>,
    send_blocked_placeholder: bool,
    _editor_subscription: Subscription,
    composer: Entity<Composer>,
    _composer_subscription: Subscription,
    window_handle: gpui::AnyWindowHandle,
    model_picker: Option<Entity<crate::model_picker::ModelPicker>>,
    composer_sending: bool,
    project_lead: Option<bool>,
    schedule_selected: bool,
    /// The delivered result the next message follows up on, until that message is sent.
    follow_up: Option<send::ResultFollowUp>,
    latest_submitted_run: Option<RunId>,
    pending_sent_drafts: Vec<PendingSentDraft>,
    /// What Runtime holds for this seat while it is busy, shown under the transcript.
    queued_messages: Vec<crate::runtime_data::QueuedMessage>,
    /// Receipts for the queued messages this view sent.
    queued_sends: Vec<queued::QueuedSend>,
    expanded_queue_message: Option<RunId>,
    taking_back: std::collections::HashSet<RunId>,
    failed_sent_drafts: Vec<(PendingSentDraft, String)>,
    stop_requested_for: Option<(SeatViewTarget, RunId)>,
    stop_error: Option<(SeatViewTarget, RunId, String)>,
    composer_error: Option<std::sync::Arc<str>>,
    provider_recovery: Option<provider_recovery::Feedback>,
    provider_recovery_id: std::rc::Rc<()>,
    provider_toast_failure_id: std::rc::Rc<std::cell::RefCell<std::rc::Rc<()>>>,
    provider_recovery_busy: bool,
    provider_toast: Option<(provider_recovery::Feedback, bool)>,
    model_status_toast: Option<(String, bool)>,
    provider_recovery_task: Option<Task<()>>,
    composer_notice: Option<String>,
    /// The pull request for the branch this seat's checkout is on; `None` until looked up.
    pull_request: Option<hull_runtime::PullRequestLookup>,
    pull_request_task: Option<Task<()>>,
    active: bool,
    unread: bool,
}

impl SeatView {
    pub(crate) fn open_work_evidence(
        &mut self,
        selection: hull_core::WorkEvidenceArtifactSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((data, _)) = &self.project_seat else {
            return;
        };
        self.file_preview.update(cx, |preview, cx| {
            preview.request_work_evidence(data.clone(), selection, window, cx);
        });
    }
    pub(crate) fn showing_open_folder(&self, cx: &gpui::App) -> bool {
        self.show_open_folder && self.transcript.read(cx).is_empty_hull_chat()
    }

    pub(crate) fn set_open_folder_prompt(
        &mut self,
        show: bool,
        project_count: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if self.show_open_folder != show || self.loaded_project_count != project_count {
            self.show_open_folder = show;
            self.loaded_project_count = project_count;
            cx.notify();
        }
    }

    fn dictation(&self, cx: &gpui::App) -> Option<Entity<Dictation>> {
        self.composer.read(cx).dictation().cloned()
    }

    fn dictation_active(&self, cx: &gpui::App) -> bool {
        self.dictation(cx)
            .is_some_and(|dictation| dictation.read(cx).is_active(cx))
    }

    pub(crate) fn target(&self) -> SeatViewTarget {
        self.target
    }

    pub(crate) fn reveal_prompt(&mut self, task: hull_core::TaskId, cx: &mut Context<Self>) {
        self.transcript
            .update(cx, |transcript, cx| transcript.reveal_prompt(task, cx));
    }

    pub(crate) fn set_team_tiles(
        &mut self,
        tiles: Option<Entity<TeamTiles>>,
        cx: &mut Context<Self>,
    ) {
        // Notifies even for the same grid: its leaving state changes the header toggle.
        let left = self.team_tiles.is_some() && tiles.is_none();
        if let Some(tiles) = &tiles {
            let (seat, transcript) = (self.target.seat, self.transcript.clone());
            tiles.update(cx, |tiles, cx| tiles.share_transcript(seat, transcript, cx));
        }
        if left {
            self.transcript.update(cx, |transcript, _| {
                transcript.set_turn_navigator_hidden(false)
            });
        }
        self.team_tiles = tiles;
        cx.notify();
    }

    pub(crate) fn seat(&self) -> Option<&RuntimeSeatView> {
        self.project_seat.as_ref().map(|(_, seat)| seat)
    }

    fn seat_name(&self) -> &str {
        self.seat().map_or("Hull", |seat| &seat.display_name)
    }

    pub(crate) fn composer_contains_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.composer.read(cx).contains_focus(window, cx)
    }

    fn active_run(&self) -> Option<RunId> {
        match &self.current_run {
            Ok(Some(run)) => Some(*run),
            _ => None,
        }
    }

    fn stoppable_run(&self) -> Option<RunId> {
        self.active_run()
            .or_else(|| self.seat().and_then(|seat| seat.background_run))
    }

    /// Stops the seat's current run; false when nothing is running.
    pub(crate) fn stop_active_run(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(run) = self.stoppable_run() else {
            return false;
        };
        self.stop_run(self.target, run, StopKind::Stop, cx);
        true
    }

    /// Interrupts the current turn so the seat reads its next queued message. Unlike Stop, this
    /// cancels only the running turn and keeps every waiting message.
    pub(crate) fn interrupt_for_queue(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(run) = self
            .active_run()
            .filter(|_| !self.queued_messages.is_empty())
        else {
            return false;
        };
        self.stop_run(self.target, run, StopKind::Interrupt, cx);
        true
    }

    pub(crate) fn toggle_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_composer(window, cx);
        if let Some(dictation) = self.dictation(cx) {
            dictation.update(cx, |dictation, cx| dictation.toggle(cx));
        }
    }

    fn stop_run(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        kind: StopKind,
        cx: &mut Context<Self>,
    ) {
        if self.target != target {
            return;
        }
        if self.stop_requested_for == Some((target, run)) {
            return;
        }
        self.stop_requested_for = Some((target, run));
        self.stop_error = None;
        let data = self.data.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            // Stopping a project seat also drops its waiting messages so it stays stopped. The
            // Hull lead keeps them: they carry Away answers that only their exact hook may claim.
            let result = match (target.project, kind) {
                (Some(project), StopKind::Stop) => data.stop_seat(project, target.seat).await,
                _ => data.cancel_run(run).await,
            };
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                if this.target != target || this.stop_requested_for != Some((target, run)) {
                    return;
                }
                if let Err(error) = result {
                    tracing::warn!(%run, %error, "failed to stop seat run");
                    this.stop_requested_for = None;
                    this.stop_error = Some((
                        target,
                        run,
                        match kind {
                            StopKind::Stop => {
                                "Could not confirm the stop. Check the seat status and try again."
                            }
                            StopKind::Interrupt => {
                                "Could not interrupt the turn. Check the seat status and try again."
                            }
                        }
                        .into(),
                    ));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn new(
        data: RuntimeHostData,
        target: SeatViewTarget,
        project_seat: Option<(RuntimeProjectData, RuntimeSeatView)>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> Result<Entity<Self>, &'static str> {
        Self::new_with_transcript(data, target, project_seat, None, window, cx)
    }

    pub(crate) fn new_with_transcript(
        data: RuntimeHostData,
        target: SeatViewTarget,
        project_seat: Option<(RuntimeProjectData, RuntimeSeatView)>,
        transcript: Option<Entity<crate::transcript::TranscriptView>>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> Result<Entity<Self>, &'static str> {
        Self::validate_target(target, project_seat.as_ref(), data.hull_seat_id())?;
        let preferences_path = crate::voice_preferences::preferences_path(data.data_dir());
        let view = cx.new(|cx| {
            Self::new_with_draft_preferences_path(
                data,
                target,
                project_seat,
                preferences_path,
                transcript,
                window,
                cx,
            )
        });
        view.update(cx, |view, cx| view.load_draft(target, window, cx));
        Ok(view)
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "Keeps view setup in one path and permits isolated preference-path tests."
    )]
    fn new_with_draft_preferences_path(
        data: RuntimeHostData,
        target: SeatViewTarget,
        project_seat: Option<(RuntimeProjectData, RuntimeSeatView)>,
        draft_preferences_path: PathBuf,
        transcript: Option<Entity<crate::transcript::TranscriptView>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_draft = crate::voice_preferences::SeatComposerDraft::default();
        let initial_draft_error: Option<String> = None;
        let seat_name = project_seat
            .as_ref()
            .map_or("Hull", |(_, seat)| seat.display_name.as_str())
            .to_owned();
        #[cfg(feature = "offscreen-capture")]
        if target.project.is_some()
            && seat_name == "Builder"
            && cx
                .try_global::<crate::offscreen_capture::CaptureScenario>()
                .is_some_and(|scenario| scenario.failed_image)
        {
            data.composer_attachments().add(
                target.project,
                target.seat,
                [std::sync::Arc::new(
                    crate::runtime_data::PendingAttachment {
                        display_name: if std::env::var("HULL_CAPTURE_FAILED_IMAGE_LONG_NAME")
                            .is_ok_and(|value| value == "1")
                        {
                            "architecture-review-and-release-screenshot.png"
                        } else {
                            "capture-image.png"
                        }
                        .into(),
                        contents: crate::runtime_data::AttachmentContent::Image {
                            media_type: "image/png".into(),
                            bytes: include_bytes!("../../../scripts/ui-capture/failed-image.png")
                                .as_slice()
                                .into(),
                        },
                    },
                )],
                false,
            );
            cx.update_global::<crate::offscreen_capture::CaptureScenario, _>(|scenario, _| {
                scenario.failed_image = false
            });
        }
        #[cfg(feature = "offscreen-capture")]
        if target.project.is_none()
            && let Some(basename) = cx
                .try_global::<crate::offscreen_capture::CaptureScenario>()
                .and_then(|scenario| scenario.attachment_basename)
        {
            data.composer_attachments().add(
                target.project,
                target.seat,
                [std::sync::Arc::new(
                    crate::runtime_data::PendingAttachment {
                        display_name: basename.into(),
                        contents: crate::runtime_data::AttachmentContent::File(
                            b"Scratch notes".as_slice().into(),
                        ),
                    },
                )],
                false,
            );
        }
        let queued_messages = data.queued_seat_messages(target).unwrap_or_default();
        let current_run = project_seat
            .as_ref()
            .map_or(Err(ViewError::Unknown), |(_, seat)| seat.current_run);
        let overflow_focus = cx.focus_handle().tab_stop(true);
        let transcript = transcript.unwrap_or_else(|| {
            cx.new(|cx| {
                crate::transcript::TranscriptView::new(
                    data.clone(),
                    target,
                    seat_name.clone(),
                    project_seat.as_ref().map(|(_, seat)| seat),
                    window,
                    cx,
                )
            })
        });
        cx.observe(&transcript, |_, _, cx| cx.notify()).detach();
        let transcript_subscription = cx.subscribe_in(
            &transcript,
            window,
            |view, _, event, window, cx| match event {
                crate::transcript::TranscriptEvent::OpenFileRequested {
                    target,
                    path,
                    lines,
                } if view.active && view.target == *target => {
                    view.file_preview.update(cx, |preview, cx| {
                        preview.request_file(path.clone(), lines.clone(), window, cx);
                    });
                }
                crate::transcript::TranscriptEvent::ContextUsageChanged { target, usage }
                    if view.target == *target && view.context_usage != *usage =>
                {
                    view.context_usage = *usage;
                    cx.notify();
                }
                crate::transcript::TranscriptEvent::OpenSeatRequested {
                    project,
                    seat,
                    task,
                } => cx.emit(SeatViewEvent::OpenSeat {
                    project: *project,
                    seat: *seat,
                    task: *task,
                }),
                crate::transcript::TranscriptEvent::Rewound { target, restored } => {
                    match (view.target == *target, restored) {
                        (true, Some(taken)) => view.restore_taken_back(taken.clone(), window, cx),
                        (true, None) => view.focus_composer(window, cx),
                        (false, Some(taken)) => {
                            view.restore_to_saved_draft(*target, taken.clone(), window, cx);
                        }
                        (false, None) => {}
                    }
                }
                _ => {}
            },
        );
        let todo_view = (target.project.is_none() || project_seat.is_some()).then(|| {
            let attention = project_seat
                .as_ref()
                .map_or(hull_core::SeatAttention::None, |(_, seat)| seat.attention);
            cx.new(|cx| {
                crate::seat_todo_view::SeatTodoView::new(
                    data.clone(),
                    target,
                    attention,
                    window,
                    cx,
                )
            })
        });
        let todo_subscription = todo_view
            .as_ref()
            .map(|view| cx.observe_in(view, window, Self::work_plan_changed));
        let editor = cx.new(|cx| {
            let mut editor = TextareaState::new(window, cx)
                .placeholder(format!("Message {seat_name}…"))
                .submit_on_enter(true);
            if !initial_draft.text.is_empty() {
                editor.set_value(initial_draft.content(), window, cx);
            }
            editor
        });
        let host_focus = editor.read(cx).focus_handle(cx);
        let file_preview = cx.new(|cx| {
            file_preview::FilePreview::new(
                data.clone(),
                target.project.map(|project| (project, target.seat)),
                project_seat
                    .as_ref()
                    .map(|(project, _)| project.project_name().to_owned()),
                host_focus,
                crate::components::CHAT_PANE_MIN_WIDTH,
                cx,
            )
        });
        let file_preview_subscriptions = [
            cx.observe(&file_preview, |_, _, cx| cx.notify()),
            cx.subscribe(&file_preview, |_, _, event, cx| match event {
                file_preview::FilePreviewEvent::BrowserVisibilityChanged => {
                    cx.emit(SeatViewEvent::FileBrowserVisibilityChanged);
                }
            }),
        ];
        let window_handle = window.window_handle();
        let editor_for_events = editor.clone();
        let editor_subscription = cx.subscribe(&editor, move |view, _, event, cx| match event {
            InputEvent::Change => {
                view.draft_edit_generation = view.draft_edit_generation.wrapping_add(1);
                view.latest_submitted_run = None;
                let raw_text = editor_for_events.read(cx).value().clone();
                let restoring_draft = view.restoring_draft.take();
                if restoring_draft.as_deref() == Some(raw_text.as_str()) {
                    cx.notify();
                    return;
                }
                if raw_text.is_empty()
                    && view.schedule_selected
                    && view
                        .data
                        .composer_attachments()
                        .get(view.target.project, view.target.seat)
                        .is_empty()
                {
                    view.schedule_selected = false;
                    let lead = view.project_lead == Some(true);
                    view.composer.update(cx, |composer, cx| {
                        composer.set_schedule_available(lead, false, cx)
                    });
                }
                if view.failed_sent_drafts.is_empty() {
                    view.composer_error = None;
                }
                view.composer_notice = None;
                if view.command_dismissed.as_deref() != Some(raw_text.as_str()) {
                    view.command_dismissed = None;
                    view.command_selected_index = None;
                    view.command_scroll.scroll_to_item(0);
                    if view.command_fallback.1.get() {
                        view.command_reveal_pending.set(true);
                    }
                }
                view.update_command_suggestions(cx);
                if let Some(dictation) = view.dictation(cx) {
                    dictation.update(cx, |dictation, cx| dictation.editor_changed(cx));
                }
                view.queue_draft(raw_text.as_str(), cx);
                cx.notify();
            }
            InputEvent::PressEnter {
                secondary: false,
                shift: false,
            } => {
                view.send_message(cx);
            }
            InputEvent::PressEnter {
                secondary: true,
                shift: false,
            } => view.send_message_with_busy_delivery_override(cx),
            _ => {}
        });
        let composer_focus = editor.read(cx).focus_handle(cx);
        composer_focus.focus(window, cx);
        let provider_recovery = provider_recovery::load(&data);
        let model_picker = (target.project.is_none() || project_seat.is_some()).then(|| {
            let model_data =
                crate::runtime_data::RuntimeModelData::new(data.clone(), target.project);
            let picker = crate::model_picker::create(model_data, cx);
            cx.observe(&picker, |_, _, cx| cx.notify()).detach();
            picker
        });
        let dictation = cx.new(|cx| Dictation::new(editor.clone(), &data, window, cx));
        let composer = cx.new(|cx| {
            Composer::new(
                composer_config(target.project.is_none() || project_seat.is_some()),
                editor.clone(),
                Some(dictation),
                cx,
            )
        });
        let composer_subscription = cx.subscribe_in(&composer, window, Self::on_composer_event);
        let mut view = Self {
            show_open_folder: false,
            loaded_project_count: None,
            data,
            project_seat,
            current_run,
            stream_run: None,
            run_change_task: None,
            run_state_task: None,
            refresh_project_home: None,
            target,
            header_details: header::HeaderDetails::default(),
            overflow_focus,
            message_task: None,
            attachment_task: None,
            effort_task: None,
            effort_retry: None,
            effort_save_owner: std::rc::Rc::new(()),
            file_mention_task: None,
            project_files: None,
            command_task: None,
            command_registry: None,
            command_dismissed: None,
            command_error_dismissed: None,
            command_enter_pending: false,
            command_selected_index: None,
            command_scroll: gpui::ScrollHandle::new(),
            command_fallback: Default::default(),
            command_fallback_was_active: std::cell::Cell::new(false),
            command_reveal_pending: Default::default(),
            command_row_focus: std::cell::RefCell::default(),
            command_footer_focus: cx.focus_handle(),
            command_footer_was_focused: Default::default(),
            welcome_scroll: gpui::ScrollHandle::new(),
            welcome_composer_top: std::rc::Rc::default(),
            docked_composer_top: std::rc::Rc::default(),
            was_welcome: false,
            composer_glide: None,
            glides: 0,
            welcome_example_focus: std::array::from_fn(|_| {
                (cx.focus_handle(), std::rc::Rc::default())
            }),
            context_usage: transcript.read(cx).context_usage(),
            transcript,
            team_tiles: None,
            file_preview,
            _file_preview_subscriptions: file_preview_subscriptions,
            terminal: None,
            terminal_task: None,
            _transcript_subscription: transcript_subscription,
            todo_view,
            todo_subscription,
            todo_open: false,
            todo_popup_focus: None,
            editor,
            draft_preferences_path,
            draft_write_running: false,
            draft_edit_generation: 0,
            restoring_draft: None,
            send_blocked_placeholder: false,
            _editor_subscription: editor_subscription,
            composer,
            _composer_subscription: composer_subscription,
            window_handle,
            model_picker,
            composer_sending: false,
            project_lead: None,
            schedule_selected: initial_draft.schedule,
            follow_up: None,
            latest_submitted_run: None,
            pending_sent_drafts: Vec::new(),
            queued_messages,
            queued_sends: Vec::new(),
            expanded_queue_message: None,
            taking_back: std::collections::HashSet::new(),
            failed_sent_drafts: Vec::new(),
            stop_requested_for: None,
            stop_error: None,
            composer_error: initial_draft_error.map(Into::into),
            provider_recovery,
            provider_recovery_id: std::rc::Rc::new(()),
            provider_toast_failure_id: std::rc::Rc::new(std::cell::RefCell::new(std::rc::Rc::new(
                (),
            ))),
            provider_recovery_busy: false,
            provider_toast: None,
            model_status_toast: None,
            provider_recovery_task: None,
            composer_notice: None,
            pull_request: None,
            pull_request_task: None,
            active: true,
            unread: false,
        };
        #[cfg(feature = "offscreen-capture")]
        if target.project.is_some()
            && seat_name == "Builder"
            && cx
                .try_global::<crate::offscreen_capture::CaptureScenario>()
                .is_some_and(|scenario| scenario.failed_image_edit_seeded)
            && let Some(root) = view
                .data
                .data_dir()
                .filter(|root| crate::offscreen_capture::is_marked_scratch(root))
            && let Ok(run) = std::fs::read_to_string(root.join("failed-image-run-id"))
            && let Ok(run) = uuid::Uuid::parse_str(run.trim())
            && !view
                .data
                .composer_attachments()
                .get(target.project, target.seat)
                .is_empty()
        {
            let attachments = view
                .data
                .composer_attachments()
                .get(target.project, target.seat);
            let run = RunId::from_uuid(run);
            view.record_pending_sent_draft(
                target,
                run,
                "Review this image.".to_owned(),
                attachments.clone(),
                cx,
            );
            view.data
                .composer_attachments()
                .remove(target.project, target.seat, &attachments);
            view.record_failed_sent_draft(
                run,
                "The selected model does not support this action. Choose a model that does, then try again.".to_owned(),
                cx,
            );
            cx.update_global::<crate::offscreen_capture::CaptureScenario, _>(|scenario, _| {
                scenario.failed_image_edit_seeded = false
            });
        }
        view.observe_run_changes(window, cx);
        view.refresh_run_state(cx);
        view.refresh_pull_request(cx);
        view
    }

    fn validate_target(
        target: SeatViewTarget,
        project_seat: Option<&(RuntimeProjectData, RuntimeSeatView)>,
        hull_seat: hull_core::SeatId,
    ) -> Result<(), &'static str> {
        if !target.is_valid(hull_seat)
            || match project_seat {
                Some((project, seat)) => {
                    target.project != Some(project.project())
                        || seat.project != project.project()
                        || seat.seat != target.seat
                }
                None => target.project.is_some(),
            }
        {
            return Err("Invalid seat view target");
        }
        Ok(())
    }

    pub(crate) fn set_refresh_project_home(&mut self, refresh: Option<Listener>) {
        self.refresh_project_home = refresh;
    }

    pub(crate) fn set_target(
        &mut self,
        data: RuntimeHostData,
        target: SeatViewTarget,
        project_seat: Option<(RuntimeProjectData, RuntimeSeatView)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        Self::validate_target(target, project_seat.as_ref(), data.hull_seat_id())?;
        let name = project_seat
            .as_ref()
            .map_or("Hull", |(_, seat)| seat.display_name.as_str())
            .to_owned();
        self.transcript.update(cx, |transcript, cx| {
            transcript.set_target(
                data.clone(),
                target,
                name.clone(),
                project_seat.as_ref().map(|(_, seat)| seat),
                cx,
            )
        });
        let target_changed = self.target != target;
        if target_changed {
            use crate::toast_stack::ToastWindowExt as _;
            self.file_preview.update(cx, |preview, cx| {
                preview.retarget(
                    data.clone(),
                    target.project.map(|project| (project, target.seat)),
                    project_seat
                        .as_ref()
                        .map(|(project, _)| project.project_name().to_owned()),
                    cx,
                );
            });
            window.remove_toast1::<Self>(("attachment", cx.entity_id()), cx);
            if let Some(dictation) = self.dictation(cx) {
                dictation.update(cx, |dictation, cx| dictation.cancel(cx));
            }
            self.save_queued_submission_on_switch(window, cx);
            self.latest_submitted_run = None;
            self.pending_sent_drafts.clear();
            self.queued_sends.clear();
            self.taking_back.clear();
            self.expanded_queue_message = None;
            self.failed_sent_drafts.clear();
            self.dismiss_provider_recovery_toast(cx);
            self.clear_effort_retry(window, cx);
            self.target = target;
            self.refresh_queued_messages(cx);
            self.context_usage = self.transcript.read(cx).context_usage();
            self.message_task = None;
            self.attachment_task = None;
            self.command_task = None;
            self.command_registry = None;
            self.command_dismissed = None;
            self.command_error_dismissed = None;
            window.remove_toast1::<Self>(("command-discovery", cx.entity_id()), cx);
            self.command_selected_index = None;
            self.command_scroll.scroll_to_item(0);
            self.composer_sending = false;
            self.project_lead = None;
            self.header_details = header::HeaderDetails::default();
            self.stop_requested_for = None;
            self.stop_error = None;
            self.provider_recovery_busy = false;
            self.provider_recovery_task = None;
            self.composer_notice = None;
            self.send_blocked_placeholder = false;
            self.editor.update(cx, |editor, cx| {
                editor.set_placeholder(format!("Message {name}…"), window, cx);
                editor.set_value(gpui_component::input::InputContent::new(""), window, cx);
            });
            self.composer_error = None;
            self.load_draft(target, window, cx);
            self.close_work_plan(cx);
            self.todo_view = (target.project.is_none() || project_seat.is_some()).then(|| {
                let attention = project_seat
                    .as_ref()
                    .map_or(hull_core::SeatAttention::None, |(_, seat)| seat.attention);
                cx.new(|cx| {
                    crate::seat_todo_view::SeatTodoView::new(
                        data.clone(),
                        target,
                        attention,
                        window,
                        cx,
                    )
                })
            });
            self.todo_subscription = self
                .todo_view
                .as_ref()
                .map(|view| cx.observe_in(view, window, Self::work_plan_changed));
            self.model_picker = (target.project.is_none() || project_seat.is_some()).then(|| {
                let model_data =
                    crate::runtime_data::RuntimeModelData::new(data.clone(), target.project);
                let picker = crate::model_picker::create(model_data, cx);
                cx.observe(&picker, |_, _, cx| cx.notify()).detach();
                picker
            });
            let dictation = self.dictation(cx);
            let composer = cx.new(|cx| {
                Composer::new(
                    composer_config(target.project.is_none() || project_seat.is_some()),
                    self.editor.clone(),
                    dictation,
                    cx,
                )
            });
            self._composer_subscription =
                cx.subscribe_in(&composer, window, Self::on_composer_event);
            self.composer = composer;
            self.current_run = Err(ViewError::Unknown);
            self.stream_run = None;
        } else if let (Some(todo), Some((project, seat))) = (&self.todo_view, &project_seat) {
            todo.update(cx, |todo, cx| todo.set_target(project, seat, window, cx));
        }
        let host_changed = !self.data.same_host(&data);
        let recovery = provider_recovery::load(&data);
        if target_changed || host_changed || self.provider_recovery != recovery {
            self.provider_recovery_id = std::rc::Rc::new(());
        }
        if host_changed && !target_changed {
            self.provider_recovery_task = None;
            self.provider_recovery_busy = false;
            self.dismiss_provider_recovery_toast(cx);
        }
        self.data = data;
        self.project_seat = project_seat;
        self.provider_recovery = recovery;
        self.refresh_run_state(cx);
        if target_changed || host_changed {
            self.refresh_pull_request(cx);
        }
        cx.notify();
        Ok(())
    }

    pub(crate) fn refresh_run_state(&mut self, cx: &mut Context<Self>) {
        let target = self.target;
        let data = self.data.clone();
        self.run_state_task = Some(cx.spawn(async move |this, cx| {
            let state = data.seat_run_state(target).await;
            // The view may have been released while the run was read.
            this.update(cx, |this, cx| {
                if this.target == target {
                    let state = state.map(|admitted| {
                        if let Some(admitted) = admitted
                            && this.stream_run != Some(admitted.run)
                            && !this
                                .pending_sent_drafts
                                .iter()
                                .any(|pending| pending.run == admitted.run)
                        {
                            match data.observe_admitted_run(admitted) {
                                Ok(started) => this.attach_started_run(started, cx),
                                Err(error) => {
                                    tracing::warn!(%error, "could not observe active seat run");
                                    this.refresh_transcript_for(target, cx);
                                }
                            }
                        }
                        admitted.map(|run| run.run)
                    });
                    if let Ok(current) = &state {
                        if this
                            .stop_requested_for
                            .is_some_and(|(_, run)| Some(run) != *current)
                        {
                            this.stop_requested_for = None;
                        }
                        if this
                            .stop_error
                            .as_ref()
                            .is_some_and(|(_, run, _)| Some(*run) != *current)
                        {
                            this.stop_error = None;
                        }
                    }
                    this.current_run = state;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn observe_run_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use hull_runtime::RuntimeChange;
        use tokio::sync::broadcast::error::RecvError;

        let mut changes = self.data.subscribe_changes();
        self.run_change_task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let event = match changes.recv().await {
                    Ok(event) => Some(event),
                    Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => break,
                };
                if this
                    .update_in(cx, |view, window, cx| {
                        let target = view.target;
                        let change = match event {
                            Some(RuntimeChange::Tools { .. }) => return,
                            Some(RuntimeChange::SeatWorkingDirectory { project, seat }) => {
                                if target
                                    == (SeatViewTarget {
                                        project: Some(project),
                                        seat,
                                    })
                                {
                                    view.transcript.update(cx, |transcript, cx| {
                                        transcript.invalidate_live_image_context(cx)
                                    });
                                }
                                return;
                            }
                            Some(RuntimeChange::Data { project, .. }) => {
                                if project.is_some() && project == target.project {
                                    view.file_preview.update(cx, |preview, cx| {
                                        preview.refresh_project_folders(cx)
                                    });
                                }
                                return;
                            }
                            Some(RuntimeChange::Todo { project, seat }) => {
                                if target == (SeatViewTarget { project, seat }) {
                                    view.refresh_todo(window, cx);
                                }
                                return;
                            }
                            Some(
                                RuntimeChange::Run(change) | RuntimeChange::Transcript(change),
                            ) => {
                                if change.project != target.project || change.owner != target.seat {
                                    return;
                                }
                                view.transcript.update(cx, |transcript, cx| {
                                    transcript.refresh_changed_run(change.run, cx)
                                });
                                if matches!(event, Some(RuntimeChange::Transcript(_))) {
                                    return;
                                }
                                Some(change)
                            }
                            None => {
                                view.refresh_transcript_for(target, cx);
                                view.refresh_todo(window, cx);
                                None
                            }
                        };
                        view.refresh_run_state(cx);
                        view.refresh_queued_messages(cx);
                        if let Some(change) = change
                            && let Some(state) = change.state
                        {
                            view.apply_run_transition(target, change.run, state, cx);
                            if state != RunState::Running {
                                view.transcript.update(cx, |transcript, cx| {
                                    transcript.settle_context_usage(change.run, cx);
                                });
                                view.look_up_pull_request(cx);
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(crate) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.refresh_pull_request(cx);
        // A welcome left behind while hidden is not a first send.
        self.was_welcome &= active;
        self.composer_glide = None;
        self.docked_composer_top.take();
        self.transcript
            .update(cx, |transcript, cx| transcript.set_active(active, cx));
        self.file_preview.update(cx, |preview, _| {
            preview.set_active(active);
            if !active {
                preview.reset_panel();
            }
        });
        if active {
            self.unread = false;
            self.restore_effort_retry_toast(cx);
            self.update_command_suggestions(cx);
        } else {
            if let Some(picker) = self.model_picker.clone() {
                let view = cx.weak_entity();
                let window = self.window_handle;
                cx.defer(move |cx| {
                    if !view
                        .read_with(cx, |view, _| {
                            !view.active && view.model_picker.as_ref() == Some(&picker)
                        })
                        .unwrap_or(false)
                    {
                        return;
                    }
                    window
                        .update(cx, |_, _, cx| {
                            picker.update(cx, |picker, cx| picker.deactivate(cx));
                        })
                        .ok();
                });
            }
            self.close_work_plan(cx);
            self.command_task = None;
            // Only the shown view opens a Terminal, so the shell never gets a session for a
            // view that already left.
            self.terminal_task = None;
            self.command_registry = None;
            self.sync_command_error_toast(cx);
            self.provider_recovery_id = std::rc::Rc::new(());
            self.dismiss_provider_recovery_toast(cx);
            self.dismiss_effort_retry_toast(cx);
            self.composer
                .update(cx, |composer, cx| composer.clear_message_toasts(cx));
            self.transcript
                .update(cx, |transcript, cx| transcript.hide_question_answers(cx));
        }
        cx.notify();
    }

    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.transcript
            .update(cx, |transcript, cx| transcript.open_find(window, cx));
    }

    pub(crate) fn has_unread(&self) -> bool {
        self.unread
    }

    fn current_draft(
        &self,
        text: &str,
        cx: &Context<Self>,
    ) -> crate::voice_preferences::SeatComposerDraft {
        crate::voice_preferences::SeatComposerDraft {
            text: text.to_owned(),
            schedule: self.schedule_selected,
            token: self.editor.read(cx).tokens().first().map(|token| {
                let range = token.range();
                (range.start, range.end)
            }),
        }
    }

    fn load_draft(&mut self, target: SeatViewTarget, window: &mut Window, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let preferences_path = self.draft_preferences_path.clone();
        let legacy_preferences_path = preferences_path.clone();
        let data_dir = data.data_dir().map(Path::to_path_buf);
        // A seat can be selected again before its background write settles. The shared pending
        // owner is newer than Store in that interval, so restore it immediately instead of
        // briefly showing an empty composer (or losing it to an early Store read).
        if let Some(draft) = data_dir.as_ref().and_then(|data_dir| {
            pending_drafts()
                .as_ref()
                .and_then(|pending| pending.get(&(data_dir.clone(), target.seat)).cloned())
        }) {
            self.schedule_selected = draft.schedule;
            self.restoring_draft = Some(draft.text.clone());
            self.editor.update(cx, |editor, cx| {
                editor.set_value(draft.content(), window, cx)
            });
            // The profile-wide writer owns this newer state and will atomically supersede the
            // legacy marker with its Store save. Do not let a concurrent Store/legacy read put
            // an older durable value (or a legacy value after a clear) back into the editor.
            return;
        }
        let cleanup_data_dir = data_dir.clone();
        let edit_generation = self.draft_edit_generation;
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            // The Store is authoritative. A broken obsolete preferences file must not hide a
            // draft that has already made it into durable seat state.
            let imported = match data.composer_draft_legacy_imported(target.seat).await {
                Ok(imported) => imported,
                Err(error) => {
                    tracing::warn!(%error, project = ?target.project, seat = %target.seat, "failed to read legacy seat composer draft import");
                    this.update(cx, |view, cx| {
                        if view.target == target { view.composer_error = Some(DRAFT_LOAD_ERROR.into()); cx.notify(); }
                    }).ok();
                    return;
                }
            };
            match data.composer_draft(target.seat).await {
                Ok(Some(draft)) => {
                    let draft = crate::voice_preferences::SeatComposerDraft {
                        text: draft.text,
                        schedule: draft.schedule,
                        token: draft.token,
                    };
                    let restore = this.clone();
                    window_handle.update(cx, move |_, window, cx| {
                        restore.update(cx, |view, cx| {
                            if view.target == target && view.draft_edit_generation == edit_generation {
                                view.schedule_selected = draft.schedule;
                                view.restoring_draft = Some(draft.text.clone());
                                view.editor.update(cx, |editor, cx| editor.set_value(draft.content(), window, cx));
                                cx.notify();
                            }
                        }).ok();
                    }).ok();
                    return;
                }
                Ok(None) if imported => return,
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%error, project = ?target.project, seat = %target.seat, "failed to load seat composer draft");
                    this.update(cx, |view, cx| {
                        if view.target == target { view.composer_error = Some(DRAFT_LOAD_ERROR.into()); cx.notify(); }
                    }).ok();
                    return;
                }
            }
            let legacy = match cx
                .background_spawn(async move {
                    crate::voice_preferences::load_seat_composer_draft(
                        &legacy_preferences_path,
                        data_dir.as_deref(),
                        target.project,
                        target.seat,
                    )
                })
                .await
            {
                Ok(Some(draft)) => draft,
                Ok(None) => crate::voice_preferences::SeatComposerDraft::default(),
                Err(error) => {
                    tracing::warn!(%error, project = ?target.project, seat = %target.seat, "failed to read legacy seat composer draft");
                    // A user save can complete while the legacy read is in flight. The Store is
                    // authoritative, so give that concurrent write one last chance to restore
                    // rather than reporting a broken obsolete file over a valid draft.
                    if let Ok(Some(draft)) = data.composer_draft(target.seat).await {
                        let draft = crate::voice_preferences::SeatComposerDraft {
                            text: draft.text,
                            schedule: draft.schedule,
                            token: draft.token,
                        };
                        let restore = this.clone();
                        window_handle.update(cx, move |_, window, cx| {
                            restore.update(cx, |view, cx| {
                                if view.target == target && view.draft_edit_generation == edit_generation {
                                    view.schedule_selected = draft.schedule;
                                    view.restoring_draft = Some(draft.text.clone());
                                    view.editor.update(cx, |editor, cx| editor.set_value(draft.content(), window, cx));
                                    cx.notify();
                                }
                            }).ok();
                        }).ok();
                        return;
                    }
                    if matches!(data.composer_draft(target.seat).await, Ok(None))
                        && matches!(data.composer_draft_legacy_imported(target.seat).await, Ok(true))
                    {
                        // A concurrent clear marks the legacy source superseded without leaving
                        // a row to restore.
                        return;
                    }
                    this.update(cx, |view, cx| {
                        if view.target == target { view.composer_error = Some(DRAFT_LOAD_ERROR.into()); cx.notify(); }
                    }).ok();
                    return;
                }
            };
            let legacy_needs_cleanup = !legacy.text.is_empty();
            let draft = match data.composer_draft(target.seat).await {
                Ok(Some(draft)) => crate::voice_preferences::SeatComposerDraft {
                    text: draft.text,
                    schedule: draft.schedule,
                    token: draft.token,
                },
                Ok(None) if legacy.text.is_empty() || imported => {
                    if !imported
                        && let Err(error) = data
                            .import_legacy_composer_draft(
                                target.seat,
                                hull_store::ComposerDraft::default(),
                            )
                            .await
                    {
                        tracing::warn!(%error, project = ?target.project, seat = %target.seat, "failed to mark empty legacy seat composer draft import");
                        this.update(cx, |view, cx| {
                            if view.target == target {
                                view.composer_error = Some(DRAFT_SAVE_ERROR.into());
                                cx.notify();
                            }
                        }).ok();
                    }
                    return;
                }
                Ok(None) => {
                    let stored = hull_store::ComposerDraft {
                        text: legacy.text.clone(),
                        schedule: legacy.schedule,
                        token: legacy.token,
                    };
                    match data.import_legacy_composer_draft(target.seat, stored).await {
                        Ok(true) => legacy.clone(),
                        Ok(false) => match data.composer_draft(target.seat).await {
                            Ok(Some(draft)) => crate::voice_preferences::SeatComposerDraft {
                                text: draft.text,
                                schedule: draft.schedule,
                                token: draft.token,
                            },
                            Ok(None) => return,
                            Err(error) => {
                                tracing::warn!(%error, project = ?target.project, seat = %target.seat, "failed to reload seat composer draft after import race");
                                this.update(cx, |view, cx| {
                                    if view.target == target {
                                        view.composer_error = Some(DRAFT_LOAD_ERROR.into());
                                        cx.notify();
                                    }
                                }).ok();
                                return;
                            }
                        },
                        Err(error) => {
                            tracing::warn!(%error, project = ?target.project, seat = %target.seat, "failed to import legacy seat composer draft");
                            this.update(cx, |view, cx| {
                                if view.target == target {
                                    view.composer_error = Some(DRAFT_SAVE_ERROR.into());
                                    cx.notify();
                                }
                            }).ok();
                            return;
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, project = ?target.project, seat = %target.seat, "failed to load seat composer draft");
                    this.update(cx, |view, cx| {
                        if view.target == target {
                            view.composer_error = Some(DRAFT_LOAD_ERROR.into());
                            cx.notify();
                        }
                    }).ok();
                    return;
                }
            };
            if legacy_needs_cleanup {
                let imported_legacy = legacy.clone();
                let cleanup = cx
                    .background_spawn(async move {
                        // Do not remove a preferences draft that changed after we copied it.
                        if crate::voice_preferences::load_seat_composer_draft(
                            &preferences_path,
                            cleanup_data_dir.as_deref(),
                            target.project,
                            target.seat,
                        )? == Some(imported_legacy)
                        {
                            crate::voice_preferences::save_seat_composer_draft(
                                &preferences_path,
                                cleanup_data_dir.as_deref(),
                                target.project,
                                target.seat,
                                &crate::voice_preferences::SeatComposerDraft::default(),
                            )?;
                        }
                        Ok::<(), String>(())
                    })
                    .await;
                if let Err(error) = cleanup {
                    tracing::warn!(%error, project = ?target.project, seat = %target.seat, "failed to remove imported legacy seat composer draft");
                }
            }
            let restore = this.clone();
            window_handle.update(cx, move |_, window, cx| {
                restore.update(cx, |view, cx| {
                    if view.target == target && view.draft_edit_generation == edit_generation {
                        view.schedule_selected = draft.schedule;
                        view.restoring_draft = Some(draft.text.clone());
                        view.editor.update(cx, |editor, cx| editor.set_value(draft.content(), window, cx));
                        cx.notify();
                    }
                }).ok();
            }).ok();
        }).detach();
    }

    /// Saves this exact draft before continuing. Typing uses `queue_draft`; actions that would
    /// otherwise hide or send the text use this barrier so a failed write leaves it recoverable.
    fn persist_draft(
        &mut self,
        text: &str,
        cx: &mut Context<Self>,
        on_saved: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let draft = self.current_draft(text, cx);
        let target = self.target;
        let data = self.data.clone();
        let data_dir = data.data_dir().map(Path::to_path_buf);
        let edit_generation = self.draft_edit_generation;
        if let Some(data_dir) = &data_dir {
            pending_drafts()
                .get_or_insert_with(HashMap::new)
                .insert((data_dir.clone(), target.seat), draft.clone());
        }
        cx.spawn(async move |this, cx| {
            let _write = draft_write_lock().lock().await;
            let edit_was_superseded = this
                .update(cx, |view, _| {
                    // Switching seats must not abandon a post-send clear for the old seat. An
                    // edit in the same seat, on the other hand, supersedes this exact draft.
                    view.target == target && view.draft_edit_generation != edit_generation
                })
                .unwrap_or(false);
            if edit_was_superseded {
                return;
            }
            let result = data
                .save_composer_draft(
                    target.seat,
                    hull_store::ComposerDraft {
                        text: draft.text.clone(),
                        schedule: draft.schedule,
                        token: draft.token,
                    },
                )
                .await;
            this.update(cx, |view, cx| match result {
                Ok(()) => {
                    if let Some(data_dir) = data_dir
                        && pending_drafts()
                            .as_ref()
                            .and_then(|pending| pending.get(&(data_dir.clone(), target.seat)))
                            == Some(&draft)
                    {
                        pending_drafts()
                            .as_mut()
                            .expect("pending drafts was checked above")
                            .remove(&(data_dir, target.seat));
                    }
                    on_saved(view, cx);
                    view.write_queued_drafts(cx);
                }
                Err(error) => view.draft_save_failed(&error, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Keeps typing off the disk: the newest draft is written in the background, one write at a
    /// time, however many keys arrive meanwhile.
    fn queue_draft(&mut self, text: &str, cx: &mut Context<Self>) {
        let draft = self.current_draft(text, cx);
        let Some(data_dir) = self.data.data_dir().map(Path::to_path_buf) else {
            return;
        };
        pending_drafts()
            .get_or_insert_with(HashMap::new)
            .insert((data_dir, self.target.seat), draft);
        self.write_queued_drafts(cx);
    }

    fn write_queued_drafts(&mut self, cx: &mut Context<Self>) {
        if self.draft_write_running {
            return;
        }
        let Some(data_dir) = self.data.data_dir().map(Path::to_path_buf) else {
            return;
        };
        if !pending_drafts()
            .as_ref()
            .is_some_and(|pending| pending.keys().any(|(path, _)| path == &data_dir))
        {
            return;
        }
        self.draft_write_running = true;
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            loop {
                // Select after taking the same lock as quit flushing. Otherwise a worker can
                // snapshot D1, let quit durably flush newer D2, then overwrite D2 with D1.
                let _write = draft_write_lock().lock().await;
                let Some(((path, seat), draft)) = pending_drafts().as_ref().and_then(|pending| {
                    pending
                        .iter()
                        .find(|((path, _), _)| path == &data_dir)
                        .map(|((path, seat), draft)| ((path.clone(), *seat), draft.clone()))
                }) else {
                    // A dropped view must not stop a started worker from draining its profile.
                    this.update(cx, |view, cx| {
                        view.draft_write_running = false;
                        cx.notify();
                    })
                    .ok();
                    return;
                };
                let result = data
                    .save_composer_draft(
                        seat,
                        hull_store::ComposerDraft {
                            text: draft.text.clone(),
                            schedule: draft.schedule,
                            token: draft.token,
                        },
                    )
                    .await;
                match result {
                    Ok(()) => {
                        if pending_drafts()
                            .as_ref()
                            .and_then(|pending| pending.get(&(path.clone(), seat)))
                            == Some(&draft)
                        {
                            pending_drafts()
                                .as_mut()
                                .expect("pending drafts was checked above")
                                .remove(&(path, seat));
                        }
                    }
                    Err(error) => {
                        // Leave every pending row intact. A new edit, an explicit retry, or quit
                        // may retry after the user fixes the underlying Store problem.
                        this.update(cx, |view, cx| {
                            view.draft_write_running = false;
                            view.draft_save_failed(&error, cx);
                        })
                        .ok();
                        return;
                    }
                }
            }
        })
        .detach();
    }

    fn draft_save_failed(&mut self, error: &str, cx: &mut Context<Self>) {
        tracing::warn!(%error, project = ?self.target.project, seat = %self.target.seat, "failed to save seat composer draft");
        self.composer_error = Some(DRAFT_SAVE_ERROR.into());
        cx.notify();
    }

    fn schedule_block_reason(&self) -> Option<&'static str> {
        if !self.schedule_selected {
            return None;
        }
        match self.project_lead {
            Some(true) => None,
            Some(false) => Some("This scheduled message needs a project lead. Choose Run now."),
            None => Some(
                "Can't confirm the project lead. Keep this scheduled draft and try again after the project loads.",
            ),
        }
    }

    pub(crate) fn set_project_lead(&mut self, is_lead: Option<bool>, cx: &mut Context<Self>) {
        if self.project_lead != is_lead {
            self.project_lead = is_lead;
            let stale_draft = is_lead == Some(false) && self.schedule_selected;
            self.composer.update(cx, |composer, cx| {
                composer.set_schedule_available(is_lead == Some(true), stale_draft, cx)
            });
            cx.notify();
        }
    }

    pub(crate) fn refresh_transcript_for(
        &mut self,
        target: SeatViewTarget,
        cx: &mut Context<Self>,
    ) {
        if self.target != target {
            return;
        }
        self.transcript.update(cx, |transcript, cx| {
            transcript.refresh_from_durable_event(cx);
        });
    }

    pub(crate) fn apply_run_transition(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        state: RunState,
        cx: &mut Context<Self>,
    ) {
        if self.target != target || state != RunState::Completed {
            return;
        }
        let Some(index) = self
            .pending_sent_drafts
            .iter()
            .position(|pending| pending.target == target && pending.run == run)
        else {
            return;
        };
        let pending = self.pending_sent_drafts.remove(index);
        self.clear_submitted_draft(&pending, cx);
        self.failed_sent_drafts
            .retain(|(failed, _)| !pending.previous_failures.contains(&failed.run));
        let shown = self.failed_sent_drafts.first().map(|(draft, _)| draft.run);
        self.transcript.update(cx, |transcript, cx| {
            transcript.live_failure = shown;
            cx.notify();
        });
    }

    pub(crate) fn refresh_questions(
        &mut self,
        decisions: Option<&[hull_core::DecisionId]>,
        cx: &mut Context<Self>,
    ) {
        self.transcript.update(cx, |transcript, cx| {
            transcript.refresh_questions(decisions, cx);
        });
    }

    fn close_work_plan(&mut self, cx: &mut Context<Self>) {
        self.todo_open = false;
        self.todo_popup_focus = None;
        if let Some(todo) = self.todo_view.clone() {
            let window = self.window_handle;
            cx.defer(move |cx| {
                window
                    .update(cx, |_, window, cx| {
                        todo.update(cx, |todo, cx| todo.set_popup_open(false, window, cx));
                    })
                    .ok();
            });
        }
    }

    fn work_plan_changed(
        &mut self,
        todo: Entity<crate::seat_todo_view::SeatTodoView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.todo_view.as_ref() != Some(&todo) {
            return;
        }
        if !todo.read(cx).has_plan_trigger() {
            let focus = self
                .todo_popup_focus
                .take()
                .and_then(|focus| focus.upgrade());
            if self.active
                && self.todo_open
                && focus.is_some_and(|focus| focus.contains_focused(window, cx))
            {
                self.focus_composer(window, cx);
            }
            self.todo_open = false;
            todo.update(cx, |todo, cx| todo.set_popup_open(false, window, cx));
        }
        cx.notify();
    }

    pub(crate) fn refresh_todo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(todo) = &self.todo_view {
            todo.update(cx, |todo, cx| todo.refresh(window, cx));
        }
    }

    pub(crate) fn attach_started_run(
        &mut self,
        mut started: crate::runtime_data::StartedRun,
        cx: &mut Context<Self>,
    ) {
        if started.project != self.target.project || started.owner != self.target.seat {
            return;
        }
        let run = started.run;
        let target = self.target;
        self.current_run = Ok(Some(run));
        self.stream_run = Some(run);
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let completion = std::mem::replace(&mut started.completion, receiver);
        cx.spawn(async move |this, cx| {
            let result = match completion.await {
                Ok(Err(hull_runtime::RuntimeError::Provider(
                    hull_runtime::ProviderError::Cancelled,
                ))) => Ok(Ok(RunState::Cancelled)),
                result => result,
            };
            let succeeded = matches!(&result, Ok(Ok(RunState::Completed)));
            let cancelled = matches!(&result, Ok(Ok(RunState::Cancelled)));
            let failure = presentation::turn_failure_message(&result);
            if let Ok(result) = result {
                // A closed transcript no longer needs the completion.
                drop(sender.send(result));
            }
            // The view may have been released while the run completed.
            this.update(cx, |this, cx| {
                if this.target == target {
                    if this.stream_run == Some(run) {
                        this.stream_run = None;
                    }
                    if let Some(failure) = failure {
                        this.record_failed_sent_draft(run, failure, cx);
                    }
                    if cancelled {
                        this.pending_sent_drafts
                            .retain(|pending| pending.run != run);
                    }
                    if succeeded {
                        if !this.active {
                            this.unread = true;
                        }
                        this.apply_run_transition(target, run, RunState::Completed, cx);
                    }
                    this.refresh_run_state(cx);
                }
            })
            .ok();
        })
        .detach();
        self.transcript.update(cx, |transcript, cx| {
            transcript.attach_started_run(started, cx);
        });
        cx.notify();
    }

    pub(crate) fn provider_settings_changed(&mut self, cx: &mut Context<Self>) {
        // A previous refresh may have read before the completed connection action.
        drop(self.provider_recovery_task.take());
        self.provider_recovery_busy = false;
        self.run_provider_settings_refresh(false, cx);
    }

    pub(crate) fn provider_credentials_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(picker) = &self.model_picker {
            picker.update(cx, |picker, cx| picker.provider_credentials_changed(cx));
        }
    }

    fn run_provider_settings_refresh(&mut self, restore_focus: bool, cx: &mut Context<Self>) {
        if self.provider_recovery_busy {
            return;
        }
        let target = self.target;
        let data = self.data.clone();
        let window_handle = self.window_handle;
        let editor = self.editor.clone();
        self.provider_recovery_busy = true;
        let failed_check = self
            .provider_recovery
            .as_ref()
            .filter(|feedback| feedback.actions == [provider_recovery::Action::Recheck])
            .cloned();
        if failed_check.is_none() && (!restore_focus || self.provider_recovery.is_none()) {
            self.provider_recovery = Some(provider_recovery::Feedback {
                message: "Refreshing provider settings…".to_owned(),
                action_label: "Working…".to_owned(),
                actions: Vec::new(),
                blocks_send: true,
            });
        }
        self.provider_recovery_task = Some(cx.spawn(async move |this, cx| {
            let result = provider_recovery::refresh_provider_settings(data.clone()).await;
            let updated = this.update(cx, |this, cx| {
                if this.target != target || !this.data.same_host(&data) {
                    return false;
                }
                this.provider_recovery_busy = false;
                if result.is_ok()
                    && let Some(picker) = &this.model_picker
                {
                    picker.update(cx, |picker, cx| picker.refresh_after_change(cx));
                }
                this.provider_recovery_id = std::rc::Rc::new(());
                this.provider_recovery = Some(match result {
                    Ok(()) => provider_recovery::load(&data)
                        .unwrap_or_else(provider_recovery::refresh_success_feedback),
                    Err(error) => {
                        failed_check.unwrap_or_else(|| provider_recovery::operation_error(error))
                    }
                });
                cx.notify();
                this.active
            });
            if restore_focus && updated.unwrap_or(false) {
                // The view or window may already be closed.
                window_handle
                    .update(cx, |_, window, cx| {
                        editor.read(cx).focus_handle(cx).focus(window, cx);
                    })
                    .ok();
            }
        }));
        cx.notify();
    }
}

#[cfg(test)]
pub(crate) mod tests;
