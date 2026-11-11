//! Host-scoped plain-text chat with durable turns and no project capabilities.

mod composer;
mod find;
mod render;
#[cfg(test)]
mod send_tests;
mod turns;

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use gpui::{
    Context, Entity, FocusHandle, Focusable, FollowMode, ListAlignment, ListState, Render,
    Subscription, Task, Window, div, list, prelude::*, px,
};
use gpui_component::{
    Disableable, IconName,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState, TextareaState},
    tooltip::Tooltip,
};
use hull_core::CommandId;
use hull_runtime::{
    HostConversationStreamEvent, HostConversationStreamUpdate, HostConversationTurn,
    HostConversationTurnState,
    commands::{CommandDiagnostic, CommandEntry, CommandKind},
};
use tokio_util::sync::CancellationToken;

use crate::composer_pill::{
    Composer, ComposerConfig, ComposerEvent, ComposerFocusMode, ComposerRecoveryNotice,
};
use crate::runtime_data::RuntimeHostData;
use crate::runtime_data::RuntimeProjectData;
use crate::{
    components::error_state,
    runtime_data::HullConversationController,
    theme::{
        BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, CONTROL_HEIGHT, META_SIZE, SURFACE_RADIUS, TITLE_SIZE,
        spacing,
    },
};

const DRAFT_SAVE_WARNING: &str =
    "Hull could not save this draft. Keep a copy before closing the app.";
const UNADMITTED_SEND_NOTICE: &str =
    "This message was not sent. Its text is saved in the conversation.";
const BLOCKED_SEND_NOTICE: &str = "A reply was already running. This message was not sent, and your draft is still here. Send it when you're ready.";
const CHANGED_DRAFT_NOTICE: &str =
    "The original message remains above. Your current draft was kept.";
const UNADMITTED_TURN_FAILURE: &str = "This message was not sent.";

#[derive(Clone, Copy, Eq, PartialEq)]
enum HistoryLoad {
    Loading,
    Ready,
    Failed,
}

#[derive(Clone, Copy, Default)]
enum ChatFindState {
    #[default]
    Closed,
    Open {
        active_match: usize,
    },
}

impl ChatFindState {
    fn is_open(self) -> bool {
        matches!(self, Self::Open { .. })
    }

    fn active_match(self) -> Option<usize> {
        match self {
            Self::Closed => None,
            Self::Open { active_match } => Some(active_match),
        }
    }

    fn set_active_match(&mut self, index: usize) {
        if let Self::Open { active_match } = self {
            *active_match = index;
        }
    }

    fn open(&mut self) {
        if matches!(self, Self::Closed) {
            *self = Self::Open { active_match: 0 };
        }
    }
}

#[derive(Clone, Copy)]
enum StreamDisposition {
    Continue,
    Reconcile,
    Settled,
    Timer,
}

enum HistoryAction {
    Poll(HostConversationTurn),
    Replace(HostConversationTurn),
    Missing,
    ShowUnavailable,
}

enum CommandSuggestionState {
    Idle,
    Loading,
    Unavailable(String),
    Ready {
        entries: Vec<CommandEntry>,
        warning: Option<String>,
        diagnostics: Vec<CommandDiagnostic>,
    },
    Failed(String),
}

pub(crate) struct HullConversationView {
    controller: HullConversationController,
    editor: Entity<TextareaState>,
    composer: Entity<Composer>,
    _composer_subscription: Subscription,
    _editor_subscription: Subscription,
    find_input: Entity<InputState>,
    _find_input_subscription: Subscription,
    find_state: ChatFindState,
    provider_notice: Option<ComposerRecoveryNotice>,
    command_source: Option<RuntimeProjectData>,
    command_suggestion_state: CommandSuggestionState,
    command_discovery_generation: u64,
    dismissed_command_generation: Option<u64>,
    focus: FocusHandle,
    turns: Vec<HostConversationTurn>,
    list: ListState,
    history_load: HistoryLoad,
    sending: bool,
    draft_save_error: Option<String>,
    submission_notice: Option<String>,
    submitted_draft: Option<String>,
    completion_effects_for: Option<CommandId>,
    send_completed_for: Option<CommandId>,
    load_task: Option<Task<()>>,
    send_task: Option<Task<()>>,
    draft_save_task: Option<Task<()>>,
    draft_revision: u64,
    composer_edit_generation: u64,
    draft_text: String,
    cancellation: Option<CancellationToken>,
    stop_requested_for: Option<CommandId>,
    stop_failure_for: Option<CommandId>,
    streaming_command: Option<CommandId>,
    streaming_text: String,
    partial_text: HashMap<CommandId, String>,
    local_errors: HashMap<CommandId, String>,
    stream_unavailable: HashSet<CommandId>,
    stream_generation: u64,
    stream_reconciling: Option<CommandId>,
    stream_task: Option<Task<()>>,
    reconcile_task: Option<Task<()>>,
    copied_command: Option<CommandId>,
    copy_generation: u64,
    copy_task: Option<Task<()>>,
    window_handle: gpui::AnyWindowHandle,
    active: bool,
    unread: bool,
    away: bool,
}

impl HullConversationView {
    fn new_composer(editor: Entity<TextareaState>, cx: &mut Context<Self>) -> Entity<Composer> {
        cx.new(|cx| {
            Composer::new(
                ComposerConfig {
                    id_prefix: "hull-chat",
                    title: None,
                    show_examples: false,
                    input_size: crate::theme::COMPOSER_INPUT_SIZE,
                    send_label: "Send message",
                    empty_send_label: "Send message unavailable: Write a message",
                    max_width: CHAT_COLUMN_MAX_WIDTH,
                    show_routine: false,
                    show_schedule: false,
                    retry_button: false,
                    show_model_chip: false,
                    provider_sign_in: false,
                    reserve_model_status_line: false,
                    focus_mode: ComposerFocusMode::Inline,
                },
                editor,
                None,
                cx,
            )
        })
    }

    pub(crate) fn new(
        controller: HullConversationController,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder("Message Hull"));
        let composer = Self::new_composer(editor.clone(), cx);
        let composer_subscription = cx.subscribe_in(
            &composer,
            window,
            |this, _, event, window, cx| match event {
                ComposerEvent::Send => this.submit(cx),
                ComposerEvent::Stop => this.stop(cx),
                ComposerEvent::RecoveryAction(_) => {
                    window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx);
                }
                _ => {}
            },
        );
        let find_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in chat"));
        let focus = cx.focus_handle().tab_stop(true);
        let editor_subscription = cx.subscribe(&editor, move |this, _, event, cx| match event {
            InputEvent::Change => {
                this.composer_edit_generation = this.composer_edit_generation.wrapping_add(1);
                this.submission_notice = None;
                this.save_draft(cx);
                this.update_command_suggestions(cx);
                cx.notify();
            }
            InputEvent::PressEnter {
                secondary: false, ..
            } => this.submit(cx),
            _ => {}
        });
        let find_input_subscription = cx.subscribe(&find_input, |this, _, event, cx| match event {
            InputEvent::Change => {
                this.find_state.set_active_match(0);
                this.reveal_find_match(cx);
                cx.notify();
            }
            InputEvent::PressEnter {
                secondary: false,
                shift,
            } => this.move_find_match(!*shift, cx),
            _ => {}
        });
        let mut view = Self {
            controller,
            editor,
            composer,
            _composer_subscription: composer_subscription,
            _editor_subscription: editor_subscription,
            find_input,
            _find_input_subscription: find_input_subscription,
            find_state: ChatFindState::Closed,
            provider_notice: None,
            command_source: None,
            command_suggestion_state: CommandSuggestionState::Idle,
            command_discovery_generation: 0,
            dismissed_command_generation: None,
            focus,
            turns: Vec::new(),
            list: ListState::new(0, ListAlignment::Bottom, px(180.)),
            history_load: HistoryLoad::Loading,
            sending: false,
            draft_save_error: None,
            submission_notice: None,
            submitted_draft: None,
            completion_effects_for: None,
            send_completed_for: None,
            load_task: None,
            send_task: None,
            draft_save_task: None,
            draft_revision: 0,
            composer_edit_generation: 0,
            draft_text: String::new(),
            cancellation: None,
            stop_requested_for: None,
            stop_failure_for: None,
            streaming_command: None,
            streaming_text: String::new(),
            partial_text: HashMap::new(),
            local_errors: HashMap::new(),
            stream_unavailable: HashSet::new(),
            stream_generation: 0,
            stream_reconciling: None,
            stream_task: None,
            reconcile_task: None,
            copied_command: None,
            copy_generation: 0,
            copy_task: None,
            window_handle: window.window_handle(),
            active: false,
            unread: false,
            away: false,
        };
        view.list.set_follow_mode(FollowMode::Tail);
        view.load_task = Some(view.startup_load(cx));
        view
    }

    pub(crate) fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_state.open();
        self.find_input.read(cx).focus_handle(cx).focus(window, cx);
        self.find_input
            .update(cx, |input, input_cx| input.select_all(window, input_cx));
        self.reveal_find_match(cx);
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_state = ChatFindState::Closed;
        self.focus_composer(window, cx);
        cx.notify();
    }

    fn search_matches(&self, cx: &mut Context<Self>) -> Vec<find::ChatFindMatch> {
        let query = self.find_input.read(cx).value().clone();
        let response_texts = self
            .turns
            .iter()
            .map(|turn| self.response_text(turn).map(|(text, _)| text))
            .collect::<Vec<_>>();
        find::conversation_find_matches(&query, &self.turns, &response_texts)
    }

    fn reveal_find_match(&self, cx: &mut Context<Self>) {
        let Some(active_match) = self.find_state.active_match() else {
            return;
        };
        let matches = self.search_matches(cx);
        if let Some(found) = matches.get(active_match % matches.len().max(1)) {
            self.list.scroll_to_reveal_item(found.turn_index);
        }
    }

    fn move_find_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(current_index) = self.find_state.active_match() else {
            return;
        };
        let matches = self.search_matches(cx);
        if matches.is_empty() {
            self.find_state.set_active_match(0);
            return;
        }

        let current = current_index % matches.len();
        let next_index = if forward {
            (current + 1) % matches.len()
        } else {
            (current + matches.len() - 1) % matches.len()
        };
        self.find_state.set_active_match(next_index);
        self.list
            .scroll_to_reveal_item(matches[next_index].turn_index);
        cx.notify();
    }

    fn edit_unadmitted_turn(
        &mut self,
        command: CommandId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(turn) = self.turns.iter().find(|turn| turn.command_id == command) else {
            return;
        };
        if !is_editable_unadmitted_turn(turn)
            || self.sending
            || !self.editor.read(cx).value().is_empty()
        {
            return;
        }

        let message = turn.user_text.clone();
        self.editor.update(cx, |editor, editor_cx| {
            editor.set_value(message, window, editor_cx);
        });
        self.focus_composer(window, cx);
    }

    pub(crate) fn set_command_source(
        &mut self,
        source: Option<RuntimeProjectData>,
        cx: &mut Context<Self>,
    ) {
        let current_project = self
            .command_source
            .as_ref()
            .map(RuntimeProjectData::project);
        let next_project = source.as_ref().map(RuntimeProjectData::project);
        if current_project == next_project {
            self.command_source = source;
            return;
        }

        self.command_source = source;
        self.command_discovery_generation = self.command_discovery_generation.wrapping_add(1);
        self.command_suggestion_state = CommandSuggestionState::Idle;
        if self.editor.read(cx).value().starts_with('/') {
            self.update_command_suggestions(cx);
        }
        cx.notify();
    }

    pub(crate) fn refresh_provider_notice(
        &mut self,
        data: &RuntimeHostData,
        cx: &mut Context<Self>,
    ) {
        use hull_runtime::ProviderRecoveryStatus;

        let notice = match data.provider_recovery_status() {
            ProviderRecoveryStatus::NoRoute => Some((
                "Add a provider in Settings to start work.".to_owned(),
                "Configure provider".to_owned(),
            )),
            ProviderRecoveryStatus::CredentialsMissing { provider_name, .. } => Some((
                format!("Sign in to {provider_name} to chat with Hull."),
                format!("Sign in to {provider_name}"),
            )),
            ProviderRecoveryStatus::Configured { .. } => None,
            ProviderRecoveryStatus::Unavailable { reason } => {
                Some((reason.to_owned(), "Open Settings".to_owned()))
            }
        };
        let Some((message, action_label)) = notice else {
            self.provider_notice = None;
            cx.notify();
            return;
        };

        self.provider_notice = Some(ComposerRecoveryNotice {
            message,
            action_label: action_label.clone(),
            actions: vec![action_label],
            busy: false,
        });
        cx.notify();
    }

    pub(crate) fn dismiss_command_suggestions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.command_suggestions_visible(cx) {
            return false;
        }
        self.dismissed_command_generation = Some(self.composer_edit_generation);
        self.focus_composer(window, cx);
        cx.notify();
        true
    }

    pub(crate) fn command_suggestions_visible(&self, cx: &Context<Self>) -> bool {
        let editor_text = self.editor.read(cx).value();
        self.dismissed_command_generation != Some(self.composer_edit_generation)
            && slash_command_query(editor_text.as_ref()).is_some()
    }

    fn update_command_suggestions(&mut self, cx: &mut Context<Self>) {
        let editor_text = self.editor.read(cx).value();
        if slash_command_query(editor_text.as_ref()).is_none() {
            return;
        }
        match &self.command_suggestion_state {
            CommandSuggestionState::Idle => self.load_command_suggestions(cx),
            CommandSuggestionState::Loading
            | CommandSuggestionState::Unavailable(_)
            | CommandSuggestionState::Ready { .. }
            | CommandSuggestionState::Failed(_) => {}
        }
    }

    pub(crate) fn retry_command_suggestions(&mut self, cx: &mut Context<Self>) {
        let editor_text = self.editor.read(cx).value();
        if slash_command_query(editor_text.as_ref()).is_some() {
            self.command_suggestion_state = CommandSuggestionState::Idle;
            self.load_command_suggestions(cx);
            cx.notify();
        }
    }

    fn load_command_suggestions(&mut self, cx: &mut Context<Self>) {
        let Some(source) = self.command_source.clone() else {
            self.command_suggestion_state = CommandSuggestionState::Unavailable(
                "Select a project to discover its commands and skills.".to_owned(),
            );
            return;
        };

        self.command_discovery_generation = self.command_discovery_generation.wrapping_add(1);
        let generation = self.command_discovery_generation;
        self.command_suggestion_state = CommandSuggestionState::Loading;
        cx.spawn(async move |this, cx| {
            let result = source.discover_commands().await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                if this.command_discovery_generation != generation {
                    return;
                }
                this.command_suggestion_state = match result {
                    Ok(registry) => CommandSuggestionState::Ready {
                        entries: registry
                            .entries()
                            .iter()
                            .filter(|entry| {
                                matches!(entry.kind, CommandKind::Custom | CommandKind::Skill)
                            })
                            .cloned()
                            .collect(),
                        warning: registry.incomplete_discovery_warning(),
                        diagnostics: registry.diagnostics().to_vec(),
                    },
                    Err(error) => CommandSuggestionState::Failed(error),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if active {
            self.unread = false;
        }
        cx.notify();
    }

    pub(crate) fn set_away(&mut self, away: bool) {
        self.away = away;
    }

    pub(crate) fn has_unread(&self) -> bool {
        self.unread
    }

    fn startup_load(&self, cx: &mut Context<Self>) -> Task<()> {
        let controller = self.controller.clone();
        let composer_edit_generation = self.composer_edit_generation;
        cx.spawn(async move |this, cx| {
            let result = async {
                controller.recover_after_restart().await?;
                let turns = controller.load().await?;
                let draft = controller.load_draft().await?;
                Ok::<_, hull_runtime::RuntimeError>((turns, draft))
            }
            .await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                match result {
                    Ok((turns, draft)) => {
                        this.history_load = HistoryLoad::Ready;
                        this.turns = turns;
                        this.list.reset(0);
                        if !this.turns.is_empty() {
                            this.list.splice(0..0, this.turns.len());
                            this.list.scroll_to_end();
                            this.list.set_follow_mode(FollowMode::Tail);
                        }
                        this.unread = false;
                        this.draft_revision = draft.revision;
                        this.draft_text.clone_from(&draft.text);
                        if this.composer_edit_generation == composer_edit_generation {
                            let editor = this.editor.clone();
                            // The view or window may already be closed.
                            this.window_handle
                                .update(cx, |_, window, cx| {
                                    editor.update(cx, |editor, cx| {
                                        editor.set_value(draft.text, window, cx);
                                    });
                                })
                                .ok();
                        } else {
                            this.save_draft(cx);
                        }
                    }
                    Err(_) => {
                        this.history_load = HistoryLoad::Failed;
                    }
                }
                cx.notify();
            })
            .ok();
        })
    }

    fn save_draft(&mut self, cx: &mut Context<Self>) {
        if self.history_load != HistoryLoad::Ready {
            return;
        }
        let text = self.editor.read(cx).value().to_string();
        if text == self.draft_text {
            return;
        }
        let Some(revision) = self.draft_revision.checked_add(1) else {
            self.draft_save_error = Some(DRAFT_SAVE_WARNING.to_owned());
            return;
        };
        self.draft_revision = revision;
        self.draft_text.clone_from(&text);
        let save = self.controller.save_draft(revision, text);
        self.draft_save_task = Some(cx.spawn(async move |this, cx| {
            let result = save.await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                if revision == this.draft_revision {
                    if result.is_err() {
                        this.draft_save_error = Some(DRAFT_SAVE_WARNING.to_owned());
                        cx.notify();
                    } else if this.draft_save_error.as_deref() == Some(DRAFT_SAVE_WARNING) {
                        this.draft_save_error = None;
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.sending || self.streaming_command.is_some() {
            if !self.editor.read(cx).value().trim().is_empty() {
                self.submission_notice = Some(BLOCKED_SEND_NOTICE.to_owned());
                cx.notify();
            }
            return;
        }
        if self.provider_notice.is_some() {
            return;
        }
        if self.history_load != HistoryLoad::Ready {
            return;
        }
        let submitted_draft = self.editor.read(cx).value().clone();
        let text = submitted_draft.trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.submission_notice = None;
        self.stop_failure_for = None;
        self.submitted_draft = Some(submitted_draft.to_string());
        self.clear_submitted_draft(&submitted_draft, self.composer_edit_generation, cx);
        self.send_completed_for = None;
        let command = CommandId::new();
        let events = self.controller.subscribe();
        let cancellation = CancellationToken::new();
        if let Some(previous) = self.streaming_command.take()
            && !self.streaming_text.is_empty()
        {
            self.partial_text
                .insert(previous, std::mem::take(&mut self.streaming_text));
        }
        self.streaming_command = Some(command);
        if let Some(state) = cx.try_global::<crate::quit_warning::QuitWarningState>() {
            state.set_response_active(true);
        }
        self.streaming_text.clear();
        self.stream_generation = self.stream_generation.wrapping_add(1);
        let generation = self.stream_generation;
        self.stream_reconciling = None;
        self.stream_unavailable.remove(&command);
        self.local_errors.remove(&command);
        self.start_stream(command, events, generation, cx);
        self.cancellation = Some(cancellation.clone());
        self.stop_requested_for = None;
        self.sending = true;
        self.turns.push(HostConversationTurn {
            command_id: command,
            user_text: text.clone(),
            assistant_text: None,
            state: HostConversationTurnState::Pending,
            failure: None,
        });
        self.list
            .splice(self.turns.len() - 1..self.turns.len() - 1, 1);
        self.list.scroll_to_end();
        self.list.set_follow_mode(FollowMode::Tail);
        let controller = self.controller.clone();
        self.send_task = Some(cx.spawn(async move |this, cx| {
            let result = controller.send(command, text, cancellation).await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                this.apply_submission(result, command, generation, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(command) = self.streaming_command else {
            return;
        };
        if self.stop_requested_for == Some(command) {
            return;
        }
        let Some(cancellation) = self.cancellation.clone() else {
            return;
        };
        self.stop_requested_for = Some(command);
        cancellation.cancel();
        cx.notify();
    }

    fn show_copied(&mut self, command: CommandId, cx: &mut Context<Self>) {
        self.copy_generation = self.copy_generation.wrapping_add(1);
        let generation = self.copy_generation;
        self.copied_command = Some(command);
        drop(self.copy_task.replace(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                if this.copy_generation == generation {
                    this.copied_command = None;
                    cx.notify();
                }
            })
            .ok();
        })));
    }
}

impl HullConversationView {
    fn follow_latest(&mut self, cx: &mut Context<Self>) {
        self.list.scroll_to_end();
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    fn retry_stream_status(&mut self, cx: &mut Context<Self>) {
        let Some(command) = self.streaming_command else {
            return;
        };
        let generation = self.stream_generation;
        let controller = self.controller.clone();
        let weak = cx.entity().downgrade();
        drop(self.reconcile_task.replace(cx.spawn(async move |_, cx| {
            reconcile_stream(&weak, &controller, command, generation, cx).await;
        })));
    }

    fn response_text(&self, turn: &HostConversationTurn) -> Option<(String, bool)> {
        (turn.state == HostConversationTurnState::Pending
            && self.streaming_command == Some(turn.command_id)
            && self.stream_reconciling != Some(turn.command_id)
            && !self.streaming_text.is_empty())
        .then(|| (self.streaming_text.clone(), false))
        .or_else(|| {
            self.partial_text
                .get(&turn.command_id)
                .cloned()
                .map(|text| (text, true))
        })
        .or_else(|| {
            (turn.state == HostConversationTurnState::Completed)
                .then(|| turn.assistant_text.clone())
                .flatten()
                .map(|text| (text, false))
        })
    }
}

enum ReconcileResult {
    Pending,
    Settled,
    Unavailable,
}

fn slash_command_query(text: &str) -> Option<&str> {
    let command_text = text.strip_prefix('/')?;
    Some(command_text.split_whitespace().next().unwrap_or_default())
}

fn stream_is_relevant(
    view: &gpui::WeakEntity<HullConversationView>,
    cx: &mut gpui::AsyncApp,
    command: CommandId,
    generation: u64,
) -> bool {
    view.update(cx, |view, _| {
        view.streaming_command == Some(command) && view.stream_generation == generation
    })
    .unwrap_or(false)
}

fn stream_needs_reconciliation(
    view: &gpui::WeakEntity<HullConversationView>,
    cx: &mut gpui::AsyncApp,
    command: CommandId,
    generation: u64,
) -> bool {
    view.update(cx, |view, _| {
        view.streaming_command == Some(command)
            && view.stream_generation == generation
            && view.stream_reconciling == Some(command)
    })
    .unwrap_or(false)
}

fn mark_stream_reconciling(
    view: &gpui::WeakEntity<HullConversationView>,
    cx: &mut gpui::AsyncApp,
    command: CommandId,
    generation: u64,
) {
    // The view or window may already be closed.
    view.update(cx, |view, cx| {
        if view.streaming_command == Some(command) && view.stream_generation == generation {
            view.stream_reconciling = Some(command);
            view.streaming_text.clear();
            view.refresh_turn_row(command);
            cx.notify();
        }
    })
    .ok();
}

async fn reconcile_stream(
    view: &gpui::WeakEntity<HullConversationView>,
    controller: &HullConversationController,
    command: CommandId,
    generation: u64,
    cx: &mut gpui::AsyncApp,
) -> ReconcileResult {
    let state = view
        .update(cx, |view, _| {
            (
                view.streaming_command == Some(command) && view.stream_generation == generation,
                view.send_completed_for == Some(command),
            )
        })
        .unwrap_or((false, false));
    if !state.0 {
        return ReconcileResult::Settled;
    }
    if !state.1 {
        return ReconcileResult::Pending;
    }

    match controller.load_turn_after_store_idle(command).await {
        Ok(Some(turn)) => view
            .update(cx, |view, cx| {
                let action = if turn.state == HostConversationTurnState::Pending {
                    HistoryAction::Poll(turn)
                } else {
                    HistoryAction::Replace(turn)
                };
                view.apply_history_action(command, generation, action, cx)
            })
            .unwrap_or(ReconcileResult::Unavailable),
        Ok(None) => {
            let submitted_draft = view
                .update(cx, |view, _| {
                    view.unadmitted_recovery_text(command, generation)
                })
                .ok()
                .flatten();
            let Some(submitted_draft) = submitted_draft else {
                return view
                    .update(cx, |view, cx| {
                        view.apply_history_action(command, generation, HistoryAction::Missing, cx)
                    })
                    .unwrap_or(ReconcileResult::Unavailable);
            };

            match controller
                .record_unadmitted_host_conversation_turn(
                    command,
                    submitted_draft.clone(),
                    UNADMITTED_TURN_FAILURE.to_owned(),
                )
                .await
            {
                Ok(turn) => view
                    .update(cx, |view, cx| {
                        view.apply_unadmitted_recovery(
                            command,
                            generation,
                            turn,
                            &submitted_draft,
                            cx,
                        )
                    })
                    .unwrap_or(ReconcileResult::Unavailable),
                Err(_) => view
                    .update(cx, |view, cx| {
                        view.apply_history_action(
                            command,
                            generation,
                            HistoryAction::ShowUnavailable,
                            cx,
                        )
                    })
                    .unwrap_or(ReconcileResult::Unavailable),
            }
        }
        Err(_) => view
            .update(cx, |view, cx| {
                view.apply_history_action(command, generation, HistoryAction::ShowUnavailable, cx)
            })
            .unwrap_or(ReconcileResult::Unavailable),
    }
}

fn is_editable_unadmitted_turn(turn: &HostConversationTurn) -> bool {
    turn.state == HostConversationTurnState::Failed
        && turn.failure.as_deref() == Some(UNADMITTED_TURN_FAILURE)
}

#[cfg(test)]
mod tests;
