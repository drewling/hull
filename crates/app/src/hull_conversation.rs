//! Host-scoped plain-text chat with durable turns and no project capabilities.

mod composer;
mod find;
mod render;
#[cfg(test)]
mod send_tests;
mod stream;

use stream::{
    HistoryAction, StreamAction, StreamSnapshot, reduce_event, reduce_history, reduce_lag,
    submission_error_needs_reconciliation,
};

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use gpui::{
    Context, Entity, FocusHandle, Focusable, FollowMode, ListAlignment, ListState, Render,
    Subscription, Task, Window, div, list, prelude::*, px,
};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    tooltip::Tooltip,
};
use hull_core::CommandId;
use hull_runtime::{
    HostConversationStreamEvent, HostConversationSubmission, HostConversationTurn,
    HostConversationTurnRecovery, HostConversationTurnState,
    commands::{CommandDiagnostic, CommandEntry, CommandKind},
};
use tokio_util::sync::CancellationToken;

use crate::composer_pill::{ComposerRecoveryAction, ComposerRecoveryNotice};
use crate::shell::runtime_data::RuntimeHostData;
use crate::shell::runtime_data::RuntimeProjectData;
use crate::{
    components::error_state,
    shell::runtime_data::HullConversationController,
    theme::{
        BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, COMPOSER_ACTION_SIZE, COMPOSER_INPUT_SIZE,
        HULL_CHAT_COMPOSER_LINE_HEIGHT, META_SIZE, SURFACE_RADIUS, TITLE_SIZE, Theme, spacing,
    },
};

const APPROX_CHARS_PER_LINE: usize = 72;
const MIN_COMPOSER_LINES: usize = 3;
const MAX_COMPOSER_LINES: usize = 10;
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
    _editor_subscription: Subscription,
    find_input: Entity<InputState>,
    _find_input_subscription: Subscription,
    find_state: ChatFindState,
    provider_notice: Option<ComposerRecoveryNotice>,
    provider_notice_action_focus: FocusHandle,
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
    stream_sequence: u64,
    partial_text: HashMap<CommandId, String>,
    local_errors: HashMap<CommandId, String>,
    stream_unavailable: HashSet<CommandId>,
    stream_generation: u64,
    stream_reconciling: HashSet<CommandId>,
    stream_task: Option<Task<()>>,
    reconcile_task: Option<Task<()>>,
    copied_command: Option<CommandId>,
    copy_generation: u64,
    copy_task: Option<Task<()>>,
    window_handle: gpui::AnyWindowHandle,
    active: bool,
    unread: bool,
}

impl HullConversationView {
    pub(crate) fn new(
        controller: HullConversationController,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder("Message Hull"));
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
            _editor_subscription: editor_subscription,
            find_input,
            _find_input_subscription: find_input_subscription,
            find_state: ChatFindState::Closed,
            provider_notice: None,
            provider_notice_action_focus: cx.focus_handle().tab_stop(true),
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
            stream_sequence: 0,
            partial_text: HashMap::new(),
            local_errors: HashMap::new(),
            stream_unavailable: HashSet::new(),
            stream_generation: 0,
            stream_reconciling: HashSet::new(),
            stream_task: None,
            reconcile_task: None,
            copied_command: None,
            copy_generation: 0,
            copy_task: None,
            window_handle: window.window_handle(),
            active: false,
            unread: false,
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

        let listener = std::rc::Rc::new(cx.listener(|_, _, window, cx| {
            window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx);
        }));
        self.provider_notice = Some(ComposerRecoveryNotice {
            message,
            action_label: action_label.clone(),
            actions: vec![ComposerRecoveryAction {
                label: action_label,
                listener,
            }],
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
            let _ = this.update(cx, |this, cx| {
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
            });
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
            let _ = this.update(cx, |this, cx| {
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
                            let _ = this.window_handle.update(cx, |_, window, cx| {
                                editor.update(cx, |editor, cx| {
                                    editor.set_value(draft.text, window, cx);
                                });
                            });
                        } else {
                            this.save_draft(cx);
                        }
                    }
                    Err(_) => {
                        this.history_load = HistoryLoad::Failed;
                    }
                }
                cx.notify();
            });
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
            let _ = this.update(cx, |this, cx| {
                if revision == this.draft_revision {
                    if result.is_err() {
                        this.draft_save_error = Some(DRAFT_SAVE_WARNING.to_owned());
                        cx.notify();
                    } else if this.draft_save_error.as_deref() == Some(DRAFT_SAVE_WARNING) {
                        this.draft_save_error = None;
                        cx.notify();
                    }
                }
            });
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
        self.stream_sequence = 0;
        self.stream_generation = self.stream_generation.wrapping_add(1);
        let generation = self.stream_generation;
        self.stream_reconciling.remove(&command);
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
            let _ = this.update(cx, |this, cx| {
                this.apply_submission(result, command, generation, cx);
            });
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
        let _ = self.copy_task.replace(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.copy_generation == generation {
                    this.copied_command = None;
                    cx.notify();
                }
            });
        }));
    }

    fn start_stream(
        &mut self,
        command: CommandId,
        mut events: tokio::sync::broadcast::Receiver<HostConversationStreamEvent>,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let controller = self.controller.clone();
        let weak = cx.entity().downgrade();
        let _ = self.stream_task.replace(cx.spawn(async move |this, cx| {
            let mut backoff = Duration::from_secs(1);
            let mut receiver_closed = false;
            loop {
                if !stream_is_relevant(&weak, cx, command, generation) {
                    break;
                }
                let backoff_timer = cx.background_executor().timer(backoff);
                let disposition = tokio::select! {
                    event = events.recv(), if !receiver_closed => match event {
                        Ok(event) if event.command_id == command => {
                            this
                                .update(cx, |this, cx| {
                                    this.apply_stream_event(command, generation, event, cx)
                                })
                                .unwrap_or(StreamDisposition::Continue)
                        }
                        Ok(_) => StreamDisposition::Continue,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            mark_stream_reconciling(&weak, cx, command, generation);
                            StreamDisposition::Reconcile
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            receiver_closed = true;
                            mark_stream_reconciling(&weak, cx, command, generation);
                            StreamDisposition::Reconcile
                        }
                    },
                    () = backoff_timer => {
                        if stream_needs_reconciliation(&weak, cx, command, generation) {
                            StreamDisposition::Reconcile
                        } else {
                            StreamDisposition::Timer
                        }
                    }
                };
                match disposition {
                    StreamDisposition::Settled => break,
                    StreamDisposition::Continue => {}
                    StreamDisposition::Timer => backoff = Duration::from_secs(1),
                    StreamDisposition::Reconcile => {
                        match reconcile_stream(&weak, &controller, command, generation, cx).await {
                            ReconcileResult::Settled => break,
                            ReconcileResult::Pending | ReconcileResult::Unavailable => {
                                backoff = (backoff * 2).min(Duration::from_secs(8));
                            }
                        }
                    }
                }
            }
        }));
    }

    fn apply_stream_event(
        &mut self,
        command: CommandId,
        generation: u64,
        event: HostConversationStreamEvent,
        cx: &mut Context<Self>,
    ) -> StreamDisposition {
        if self.streaming_command != Some(command) || self.stream_generation != generation {
            return StreamDisposition::Continue;
        }
        let snapshot = StreamSnapshot {
            command,
            generation,
            last_sequence: self.stream_sequence,
            reconciling: self.stream_reconciling.contains(&command),
        };
        let (snapshot, action) = reduce_event(snapshot, self.stream_generation, event);
        self.stream_sequence = snapshot.last_sequence;
        if snapshot.reconciling {
            self.stream_reconciling.insert(command);
        }
        match action {
            StreamAction::Ignore => StreamDisposition::Continue,
            StreamAction::Append(text) => {
                self.streaming_text.push_str(&text);
                self.refresh_turn_row(command);
                cx.notify();
                StreamDisposition::Continue
            }
            StreamAction::Settle(turn) => {
                self.accept_settled_turn(command, turn, cx);
                cx.notify();
                StreamDisposition::Settled
            }
            StreamAction::Reconcile => {
                self.streaming_text.clear();
                self.refresh_turn_row(command);
                cx.notify();
                StreamDisposition::Reconcile
            }
        }
    }

    fn accept_settled_turn(
        &mut self,
        command: CommandId,
        turn: HostConversationTurn,
        cx: &mut Context<Self>,
    ) {
        if turn.command_id != command {
            return;
        }
        if turn.state == HostConversationTurnState::Completed {
            self.apply_completed_turn_effects(command);
        }
        if turn.state == HostConversationTurnState::Completed {
            self.submitted_draft = None;
            self.local_errors.remove(&command);
        }
        self.send_completed_for = None;
        self.stream_reconciling.remove(&command);
        self.stream_unavailable.remove(&command);
        if turn.state == HostConversationTurnState::Completed {
            self.partial_text.remove(&command);
        } else if !self.streaming_text.is_empty() {
            self.partial_text
                .insert(command, std::mem::take(&mut self.streaming_text));
        }
        self.replace_turn(turn);
        if self.streaming_command == Some(command) {
            if let Some(state) = cx.try_global::<crate::quit_warning::QuitWarningState>() {
                state.set_response_active(false);
            }
            self.streaming_command = None;
            self.stream_sequence = 0;
            self.stop_requested_for = None;
            self.stop_failure_for = None;
        }
    }

    fn apply_completed_turn_effects(&mut self, command: CommandId) {
        if self.completion_effects_for == Some(command) {
            return;
        }
        self.completion_effects_for = Some(command);
        if !self.active {
            self.unread = true;
        }
    }

    fn apply_history_action(
        &mut self,
        command: CommandId,
        generation: u64,
        action: HistoryAction,
        cx: &mut Context<Self>,
    ) -> ReconcileResult {
        match action {
            HistoryAction::Poll(turn) => {
                if self.streaming_command == Some(command) && self.stream_generation == generation {
                    self.stream_unavailable.remove(&command);
                    self.replace_turn(turn);
                    cx.notify();
                }
                ReconcileResult::Pending
            }
            HistoryAction::Replace(turn) => {
                if self.streaming_command == Some(command) && self.stream_generation == generation {
                    self.accept_settled_turn(command, turn, cx);
                    cx.notify();
                }
                ReconcileResult::Settled
            }
            HistoryAction::Missing => {
                if self.streaming_command != Some(command) || self.stream_generation != generation {
                    return ReconcileResult::Settled;
                }
                self.stream_unavailable.insert(command);
                self.refresh_turn_row(command);
                cx.notify();
                ReconcileResult::Unavailable
            }
            HistoryAction::ShowUnavailable => {
                if self.streaming_command == Some(command) && self.stream_generation == generation {
                    self.stream_unavailable.insert(command);
                    self.refresh_turn_row(command);
                    cx.notify();
                }
                ReconcileResult::Unavailable
            }
        }
    }

    fn unadmitted_recovery_text(&self, command: CommandId, generation: u64) -> Option<String> {
        if self.streaming_command != Some(command)
            || self.stream_generation != generation
            || self.send_completed_for != Some(command)
            || !self.local_errors.contains_key(&command)
            || self.partial_text.contains_key(&command)
            || !self.streaming_text.is_empty()
        {
            return None;
        }

        self.submitted_draft.clone()
    }

    fn apply_unadmitted_recovery(
        &mut self,
        command: CommandId,
        generation: u64,
        outcome: HostConversationTurnRecovery,
        submitted_draft: &str,
        cx: &mut Context<Self>,
    ) -> ReconcileResult {
        let Some(expected_text) = self.unadmitted_recovery_text(command, generation) else {
            return ReconcileResult::Settled;
        };
        if expected_text != submitted_draft {
            return self.apply_history_action(
                command,
                generation,
                HistoryAction::ShowUnavailable,
                cx,
            );
        }

        match outcome {
            HostConversationTurnRecovery::InsertedFailed(turn) => {
                if turn.command_id != command
                    || turn.state != HostConversationTurnState::Failed
                    || turn.failure.as_deref() != Some(UNADMITTED_TURN_FAILURE)
                {
                    return self.apply_history_action(
                        command,
                        generation,
                        HistoryAction::ShowUnavailable,
                        cx,
                    );
                }
                // The composer was cleared on send. An empty composer gets the message
                // back so the text is never lost. A newer draft is left alone.
                let editor_text = self.editor.read(cx).value().to_string();
                let draft_unchanged = editor_text == submitted_draft || editor_text.is_empty();
                if editor_text.is_empty() {
                    self.restore_composer_text(submitted_draft, cx);
                }
                self.submission_notice = Some(
                    if draft_unchanged {
                        UNADMITTED_SEND_NOTICE
                    } else {
                        CHANGED_DRAFT_NOTICE
                    }
                    .to_owned(),
                );
                self.apply_history_action(command, generation, HistoryAction::Replace(turn), cx)
            }
            HostConversationTurnRecovery::Existing(turn) => {
                self.apply_history_action(command, generation, reduce_history(Ok(Some(turn))), cx)
            }
        }
    }

    fn restore_composer_text(&self, text: &str, cx: &mut Context<Self>) {
        let editor = self.editor.clone();
        let window_handle = self.window_handle;
        let text = text.to_owned();
        cx.defer(move |cx| {
            let result = window_handle.update(cx, |_, window, cx| {
                editor.update(cx, |editor, editor_cx| {
                    if editor.value().is_empty() {
                        editor.set_value(text, window, editor_cx);
                    }
                });
            });
            if let Err(error) = result {
                tracing::warn!(%error, "Hull chat window was unavailable while restoring a draft");
            }
        });
    }

    fn clear_submitted_draft(
        &self,
        submitted_draft: &str,
        edit_generation: u64,
        cx: &mut Context<Self>,
    ) {
        if self.composer_edit_generation != edit_generation
            || self.editor.read(cx).value().as_str() != submitted_draft
        {
            return;
        }

        let entity = cx.entity();
        let editor = self.editor.clone();
        let window_handle = self.window_handle;
        let submitted_draft = submitted_draft.to_owned();
        cx.defer(move |cx| {
            let result = window_handle.update(cx, |_, window, cx| {
                let generation_matches =
                    entity.update(cx, |view, _| view.composer_edit_generation == edit_generation);
                if generation_matches {
                    editor.update(cx, |editor, editor_cx| {
                        let marked_text = gpui::EntityInputHandler::marked_text_range(
                            editor,
                            window,
                            editor_cx,
                        );
                        if marked_text.is_none() && editor.value().as_str() == submitted_draft {
                            editor.set_value(String::new(), window, editor_cx);
                        }
                    });
                }
            });
            match result {
                Ok(()) => {}
                Err(error) => {
                    tracing::warn!(%error, "Hull chat window was unavailable after reply completion");
                }
            }
        });
    }

    fn replace_turn(&mut self, turn: HostConversationTurn) {
        let command = turn.command_id;
        let index = self
            .turns
            .iter()
            .position(|existing| existing.command_id == command);
        if let Some(index) = index {
            self.turns[index] = turn;
            self.list.splice(index..index + 1, 1);
        } else {
            self.turns.push(turn);
            self.list
                .splice(self.turns.len() - 1..self.turns.len() - 1, 1);
        }
    }

    fn refresh_turn_row(&mut self, command: CommandId) {
        if let Some(index) = self
            .turns
            .iter()
            .position(|turn| turn.command_id == command)
        {
            self.list.splice(index..index + 1, 1);
        }
    }

    fn apply_submission(
        &mut self,
        result: Result<HostConversationSubmission, hull_runtime::RuntimeError>,
        command: CommandId,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if generation != self.stream_generation {
            return;
        }
        let stop_requested = self.stop_requested_for == Some(command);
        self.send_completed_for = Some(command);
        self.sending = false;
        match result {
            Ok(submission) => {
                let turn = submission.turn;
                self.local_errors.remove(&command);
                if turn.state == HostConversationTurnState::Pending {
                    self.replace_turn(turn);
                } else {
                    self.cancellation = None;
                    self.stop_requested_for = None;
                    self.stop_failure_for = None;
                    self.accept_settled_turn(command, turn, cx);
                }
            }
            Err(error) => {
                self.cancellation = None;
                self.stop_requested_for = None;
                self.stop_failure_for = None;
                let durable_turn = self.turns.iter().find(|turn| turn.command_id == command);
                let completed = durable_turn.is_some_and(|turn| {
                    turn.command_id == command && turn.state == HostConversationTurnState::Completed
                });
                if !submission_error_needs_reconciliation(
                    command,
                    generation,
                    self.streaming_command,
                    self.stream_generation,
                    durable_turn,
                ) {
                    // A stream/history terminal is durable authority, even if the send future
                    // reports an error after that terminal has already reached the view. Stale
                    // command results are ignored for the same reason.
                    if completed {
                        self.apply_completed_turn_effects(command);
                    }
                    cx.notify();
                    return;
                }
                if stop_requested {
                    self.stop_failure_for = Some(command);
                }
                if !self.streaming_text.is_empty() {
                    self.partial_text
                        .insert(command, std::mem::take(&mut self.streaming_text));
                }
                self.local_errors.insert(command, error.to_string());
                self.stream_reconciling.insert(command);
                self.refresh_turn_row(command);
            }
        }
        cx.notify();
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
        let _ = self.reconcile_task.replace(cx.spawn(async move |_, cx| {
            let _ = reconcile_stream(&weak, &controller, command, generation, cx).await;
        }));
    }

    fn response_text(&self, turn: &HostConversationTurn) -> Option<(String, bool)> {
        (turn.state == HostConversationTurnState::Pending
            && self.streaming_command == Some(turn.command_id)
            && !self.stream_reconciling.contains(&turn.command_id)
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
            && view.stream_reconciling.contains(&command)
    })
    .unwrap_or(false)
}

fn mark_stream_reconciling(
    view: &gpui::WeakEntity<HullConversationView>,
    cx: &mut gpui::AsyncApp,
    command: CommandId,
    generation: u64,
) {
    let _ = view.update(cx, |view, cx| {
        if view.streaming_command == Some(command) && view.stream_generation == generation {
            let snapshot = StreamSnapshot {
                command,
                generation,
                last_sequence: view.stream_sequence,
                reconciling: view.stream_reconciling.contains(&command),
            };
            let (snapshot, _) = reduce_lag(snapshot);
            view.stream_reconciling = HashSet::from([command]);
            view.stream_sequence = snapshot.last_sequence;
            view.streaming_text.clear();
            view.refresh_turn_row(command);
            cx.notify();
        }
    });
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
                view.apply_history_action(command, generation, reduce_history(Ok(Some(turn))), cx)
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
                Ok(outcome) => view
                    .update(cx, |view, cx| {
                        view.apply_unadmitted_recovery(
                            command,
                            generation,
                            outcome,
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
mod tests {
    use super::*;
    use hull_runtime::{Runtime, ShutdownMode, Store};
    use std::time::{Duration, Instant};

    fn test_controller() -> (
        tempfile::TempDir,
        tokio::runtime::Runtime,
        HullConversationController,
    ) {
        let root = tempfile::tempdir().expect("isolated chat data directory");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test Runtime executor starts");
        let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
        let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![])
            .expect("test Runtime starts");
        let controller = HullConversationController::new(runtime, executor.handle().clone());
        (root, executor, controller)
    }

    #[gpui::test]
    fn draft_typed_during_startup_load_survives_runtime_restart(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let root = tempfile::tempdir().expect("isolated chat data directory");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test Runtime executor starts");
        let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
        let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![])
            .expect("test Runtime starts");
        let controller =
            HullConversationController::new(runtime.clone(), executor.handle().clone());
        let startup_controller = controller.clone();
        let (host, window) = test_cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| HullConversationView::new(startup_controller, window, cx));
            ConversationHost { view }
        });
        let expected_draft = "Draft typed while conversation history loads";

        window.update(|window, cx| {
            let view = host.read(cx).view.clone();
            view.update(cx, |view, cx| view.focus_composer(window, cx));
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        let composer_focused = window.update(|window, cx| {
            let view = host.read(cx).view.read(cx);
            view.editor.read(cx).focus_handle(cx).is_focused(window)
        });
        assert!(composer_focused, "composer should receive simulated input");
        window.simulate_input(expected_draft);

        let input_state = window.update(|_, cx| {
            let view = host.read(cx).view.read(cx);
            (
                matches!(view.history_load, HistoryLoad::Loading),
                view.editor.read(cx).value().to_string(),
            )
        });
        assert_eq!(input_state, (true, expected_draft.to_owned()));

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let _ = executor.block_on(controller.load_draft());
            window.run_until_parked();
            if window
                .update(|_, cx| host.read(cx).view.read(cx).history_load != HistoryLoad::Loading)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "conversation startup load did not finish"
            );
        }

        let composer_value = window.update(|_, cx| {
            host.read(cx)
                .view
                .read(cx)
                .editor
                .read(cx)
                .value()
                .to_string()
        });
        assert_eq!(composer_value, expected_draft);

        let save_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            window.run_until_parked();
            let saved = executor
                .block_on(controller.load_draft())
                .expect("draft can be read before Runtime restart");
            if saved.text == expected_draft {
                break;
            }
            assert!(
                Instant::now() < save_deadline,
                "startup draft edit was not persisted"
            );
        }

        executor
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .expect("first Runtime shuts down cleanly");
        let reopened_runtime = Runtime::new(
            Store::open(root.path().join("hull.sqlite"))
                .expect("Store reopens from same data directory"),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .expect("Runtime reopens from same data directory");
        let reopened_controller =
            HullConversationController::new(reopened_runtime.clone(), executor.handle().clone());
        let reopened_draft = executor
            .block_on(reopened_controller.load_draft())
            .expect("draft loads after Runtime restart");
        assert_eq!(reopened_draft.text, expected_draft);
        executor
            .block_on(reopened_runtime.shutdown(ShutdownMode::Drain))
            .expect("reopened Runtime shuts down cleanly");
    }

    fn pending_turn(command_id: CommandId) -> HostConversationTurn {
        HostConversationTurn {
            command_id,
            user_text: "hello".into(),
            assistant_text: None,
            state: HostConversationTurnState::Pending,
            failure: None,
        }
    }

    struct ConversationHost {
        view: Entity<HullConversationView>,
    }

    impl Render for ConversationHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.view.clone())
        }
    }

    #[gpui::test]
    fn stop_stays_pending_until_runtime_send_completion(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();
        let command = CommandId::new();
        let (host, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
            ConversationHost { view }
        });
        let cancellation = CancellationToken::new();

        window.update(|window, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                drop(view.load_task.take());
                view.history_load = HistoryLoad::Ready;
                view.stream_generation = 1;
                view.streaming_command = Some(command);
                view.sending = true;
                view.cancellation = Some(cancellation.clone());
                view.editor.update(cx, |editor, editor_cx| {
                    editor.set_value("keep this draft", window, editor_cx);
                });
                view.submitted_draft = Some("keep this draft".to_owned());

                view.turns.push(pending_turn(command));
                view.list.splice(0..0, 1);
                view.stop(cx);
                view.stop(cx);
            });
        });
        assert!(cancellation.is_cancelled());
        assert!(window.update(|_, cx| {
            let view = host.read(cx).view.read(cx);
            view.sending && view.stop_requested_for == Some(command)
        }));
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("hull-chat-stopping").is_some());

        window.update(|_, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                let mut turn = pending_turn(command);
                turn.state = HostConversationTurnState::Uncertain;
                view.apply_submission(
                    Ok(HostConversationSubmission {
                        turn,
                        admitted_new: true,
                    }),
                    command,
                    1,
                    cx,
                );
            });
        });
        assert!(window.update(|_, cx| {
            let view = host.read(cx).view.read(cx);
            !view.sending
                && view.stop_requested_for.is_none()
                && view.stop_failure_for.is_none()
                && view.turns[0].state == HostConversationTurnState::Uncertain
                && view.editor.read(cx).value() == "keep this draft"
        }));
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("hull-chat-stopping").is_none());
        assert!(window.debug_bounds("hull-unconfirmed-status").is_some());
    }

    #[gpui::test]
    fn send_while_reply_runs_keeps_draft_and_shows_notice(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();
        let command = CommandId::new();
        let (host, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
            ConversationHost { view }
        });

        window.update(|window, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                drop(view.load_task.take());
                view.history_load = HistoryLoad::Ready;
                view.stream_generation = 1;
                view.streaming_command = Some(command);
                view.turns.push(pending_turn(command));
                view.list.splice(0..0, 1);
                view.editor.update(cx, |editor, editor_cx| {
                    editor.set_value("second message", window, editor_cx);
                });

                view.submit(cx);

                assert!(!view.sending);
                assert!(view.send_task.is_none());
                assert_eq!(view.turns.len(), 1);
                assert_eq!(view.editor.read(cx).value(), "second message");
                assert_eq!(view.submission_notice.as_deref(), Some(BLOCKED_SEND_NOTICE));
            });
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("hull-chat-submission-notice").is_some());
    }

    #[gpui::test]
    fn failed_stop_shows_status_recovery_without_resending(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();
        let command = CommandId::new();
        let retry_id: &'static str =
            Box::leak(format!("hull-refresh-status-{command}").into_boxed_str());
        let (host, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
            ConversationHost { view }
        });
        let cancellation = CancellationToken::new();

        window.update(|_, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                drop(view.load_task.take());
                view.history_load = HistoryLoad::Ready;
                view.stream_generation = 1;
                view.streaming_command = Some(command);
                view.sending = true;
                view.cancellation = Some(cancellation);
                view.turns.push(pending_turn(command));
                view.list.splice(0..0, 1);
                view.stop(cx);
                view.apply_submission(
                    Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                    command,
                    1,
                    cx,
                );
            });
        });

        assert!(window.update(|_, cx| {
            let view = host.read(cx).view.read(cx);
            !view.sending
                && view.stop_requested_for.is_none()
                && view.stop_failure_for == Some(command)
                && view.local_errors.contains_key(&command)
                && view.local_errors.get(&command)
                    == Some(&hull_runtime::RuntimeError::StoreWorkerFailed.to_string())
                && view.stream_reconciling.contains(&command)
        }));
        window.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(800.)));
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("hull-chat-stop-failure").is_some());
        assert!(window.debug_bounds(retry_id).is_some());

        window.update(|_, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                view.accept_settled_turn(
                    command,
                    HostConversationTurn {
                        command_id: command,
                        user_text: "failed message".to_owned(),
                        assistant_text: None,
                        state: HostConversationTurnState::Uncertain,
                        failure: None,
                    },
                    cx,
                );
            });
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("hull-runtime-error").is_some());
        assert!(window.debug_bounds("hull-unconfirmed-status").is_none());
    }

    #[gpui::test]
    fn late_send_error_keeps_completed_turn_effects(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();
        let (host, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
            ConversationHost { view }
        });

        let first = CommandId::new();
        window.update(|window, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                view.history_load = HistoryLoad::Ready;
                view.stream_generation = 1;
                view.sending = true;
                view.active = false;
                view.submitted_draft = Some("first message".to_owned());
                view.editor.update(cx, |editor, cx| {
                    editor.set_value("", window, cx);
                });

                view.turns.push(HostConversationTurn {
                    command_id: first,
                    user_text: "first message".into(),
                    assistant_text: Some("completed reply".into()),
                    state: HostConversationTurnState::Completed,
                    failure: None,
                });
                view.apply_submission(
                    Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                    first,
                    1,
                    cx,
                );
            });
        });
        window.run_until_parked();
        let first_state = window.update(|_, cx| {
            let view = host.read(cx).view.read(cx);
            (
                view.editor.read(cx).value().to_string(),
                view.unread,
                view.local_errors.contains_key(&first),
            )
        });
        assert_eq!(first_state, (String::new(), true, false));
    }

    #[gpui::test]
    fn late_stream_completion_after_send_error_preserves_newer_draft_and_sets_unread(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();
        let command = CommandId::new();
        let (host, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
            ConversationHost { view }
        });

        window.update(|window, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                view.history_load = HistoryLoad::Ready;
                view.streaming_command = Some(command);
                view.stream_generation = 1;
                view.sending = true;
                view.active = false;
                view.unread = false;
                view.submitted_draft = Some("submitted draft".to_owned());
                view.editor.update(cx, |editor, cx| {
                    editor.set_value("newer draft", window, cx);
                });

                view.turns.push(HostConversationTurn {
                    command_id: command,
                    user_text: "submitted draft".to_owned(),
                    assistant_text: None,
                    state: HostConversationTurnState::Pending,
                    failure: None,
                });
                view.list.splice(0..0, 1);

                view.apply_submission(
                    Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                    command,
                    1,
                    cx,
                );
                let disposition = view.apply_stream_event(
                    command,
                    1,
                    HostConversationStreamEvent {
                        command_id: command,
                        sequence: 1,
                        update: hull_runtime::HostConversationStreamUpdate::TurnSettled(
                            HostConversationTurn {
                                command_id: command,
                                user_text: "submitted draft".to_owned(),
                                assistant_text: Some("completed reply".to_owned()),
                                state: HostConversationTurnState::Completed,
                                failure: None,
                            },
                        ),
                    },
                    cx,
                );
                assert!(matches!(disposition, StreamDisposition::Settled));
            });
        });
        window.run_until_parked();

        let settled = window.update(|_, cx| {
            let view = host.read(cx).view.read(cx);
            (
                view.editor.read(cx).value().to_string(),
                view.unread,
                view.local_errors.contains_key(&command),
                view.streaming_command,
            )
        });
        assert_eq!(settled, ("newer draft".to_owned(), true, false, None));
    }

    #[gpui::test]
    fn missing_send_row_does_not_unlock_without_durable_recovery(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();
        let command = CommandId::new();
        let (host, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
            ConversationHost { view }
        });

        window.update(|window, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                view.history_load = HistoryLoad::Ready;
                view.streaming_command = Some(command);
                view.stream_generation = 1;
                view.sending = true;
                view.submitted_draft = Some("original draft".to_owned());
                view.stream_reconciling.insert(command);
                view.editor.update(cx, |editor, cx| {
                    editor.set_value("original draft", window, cx);
                });

                view.turns.push(HostConversationTurn {
                    command_id: command,
                    user_text: "original draft".into(),
                    assistant_text: None,
                    state: HostConversationTurnState::Pending,
                    failure: None,
                });
                view.list.splice(0..0, 1);
                view.apply_submission(
                    Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                    command,
                    1,
                    cx,
                );

                assert!(matches!(
                    view.apply_history_action(command, 1, reduce_history(Err(())), cx),
                    ReconcileResult::Unavailable
                ));
                assert_eq!(view.streaming_command, Some(command));
                assert_eq!(view.turns.len(), 1);

                assert!(matches!(
                    view.apply_history_action(command, 1, reduce_history(Ok(None)), cx),
                    ReconcileResult::Unavailable
                ));
                assert_eq!(view.streaming_command, Some(command));
                assert_eq!(view.turns.len(), 1);
                assert_eq!(view.editor.read(cx).value().as_str(), "original draft");
                assert_eq!(view.submission_notice, None);
            });
        });
    }

    #[gpui::test]
    fn rejected_send_keeps_original_visible_when_draft_was_edited(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();

        for current_draft in ["newer draft", "another draft"] {
            let command = CommandId::new();
            let current_draft = current_draft.to_owned();
            let (host, window) = test_cx.add_window_view(|window, cx| {
                let view = cx.new(|cx| HullConversationView::new(controller.clone(), window, cx));
                ConversationHost { view }
            });

            window.update(|window, cx| {
                let entity = host.read(cx).view.clone();
                entity.update(cx, |view, cx| {
                    view.history_load = HistoryLoad::Ready;
                    view.streaming_command = Some(command);
                    view.stream_generation = 1;
                    view.sending = true;
                    view.submitted_draft = Some("original message".to_owned());
                    view.stream_reconciling.insert(command);
                    view.editor.update(cx, |editor, cx| {
                        editor.set_value(current_draft.clone(), window, cx);
                    });

                    view.turns.push(HostConversationTurn {
                        command_id: command,
                        user_text: "original message".to_owned(),
                        assistant_text: None,
                        state: HostConversationTurnState::Pending,
                        failure: None,
                    });
                    view.list.splice(0..0, 1);
                    view.apply_submission(
                        Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                        command,
                        1,
                        cx,
                    );

                    let recovered_turn = HostConversationTurn {
                        command_id: command,
                        user_text: "original message".to_owned(),
                        assistant_text: None,
                        state: HostConversationTurnState::Failed,
                        failure: Some(UNADMITTED_TURN_FAILURE.to_owned()),
                    };
                    assert!(matches!(
                        view.apply_unadmitted_recovery(
                            command,
                            1,
                            HostConversationTurnRecovery::InsertedFailed(recovered_turn),
                            "original message",
                            cx,
                        ),
                        ReconcileResult::Settled
                    ));
                    assert_eq!(view.streaming_command, None);
                    assert_eq!(view.turns.len(), 1);
                    assert_eq!(view.turns[0].user_text, "original message");
                    assert_eq!(view.turns[0].state, HostConversationTurnState::Failed);
                    assert_eq!(
                        view.turns[0].failure.as_deref(),
                        Some(UNADMITTED_TURN_FAILURE)
                    );
                    assert_eq!(view.editor.read(cx).value().as_str(), current_draft);
                    assert_eq!(
                        view.submission_notice.as_deref(),
                        Some(CHANGED_DRAFT_NOTICE)
                    );
                });
            });
        }
    }

    #[gpui::test]
    fn send_clears_composer_and_rejected_send_restores_it(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();
        let (host, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
            ConversationHost { view }
        });

        let command = window.update(|window, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                drop(view.load_task.take());
                view.history_load = HistoryLoad::Ready;
                view.editor.update(cx, |editor, editor_cx| {
                    editor.set_value("hello there", window, editor_cx);
                });
                view.submit(cx);
                view.streaming_command
            })
        });
        window.run_until_parked();
        let command = command.expect("send started");
        window.update(|_, cx| {
            let view = host.read(cx).view.read(cx);
            assert_eq!(view.editor.read(cx).value().as_str(), "");
            assert_eq!(view.turns[0].user_text, "hello there");
        });

        window.update(|_, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                let generation = view.stream_generation;
                view.apply_submission(
                    Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                    command,
                    generation,
                    cx,
                );
                let failed = HostConversationTurn {
                    command_id: command,
                    user_text: "hello there".to_owned(),
                    assistant_text: None,
                    state: HostConversationTurnState::Failed,
                    failure: Some(UNADMITTED_TURN_FAILURE.to_owned()),
                };
                view.apply_unadmitted_recovery(
                    command,
                    generation,
                    HostConversationTurnRecovery::InsertedFailed(failed),
                    "hello there",
                    cx,
                );
            });
        });
        window.run_until_parked();
        window.update(|_, cx| {
            let view = host.read(cx).view.read(cx);
            assert_eq!(view.editor.read(cx).value().as_str(), "hello there");
            assert_eq!(view.turns[0].user_text, "hello there");
        });
    }

    #[gpui::test]
    fn durable_unadmitted_turn_preserves_matching_draft(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();
        let command = CommandId::new();
        let (host, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
            ConversationHost { view }
        });

        window.update(|window, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                view.history_load = HistoryLoad::Ready;
                view.streaming_command = Some(command);
                view.stream_generation = 1;
                view.sending = true;
                view.submitted_draft = Some("original message".to_owned());
                view.stream_reconciling.insert(command);
                view.editor.update(cx, |editor, cx| {
                    editor.set_value("original message", window, cx);
                });

                view.turns.push(HostConversationTurn {
                    command_id: command,
                    user_text: "original message".to_owned(),
                    assistant_text: None,
                    state: HostConversationTurnState::Pending,
                    failure: None,
                });
                view.list.splice(0..0, 1);
                view.apply_submission(
                    Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                    command,
                    1,
                    cx,
                );

                assert!(matches!(
                    view.apply_unadmitted_recovery(
                        command,
                        1,
                        HostConversationTurnRecovery::InsertedFailed(HostConversationTurn {
                            command_id: command,
                            user_text: "original message".to_owned(),
                            assistant_text: None,
                            state: HostConversationTurnState::Failed,
                            failure: Some(UNADMITTED_TURN_FAILURE.to_owned()),
                        }),
                        "original message",
                        cx,
                    ),
                    ReconcileResult::Settled
                ));
            });
        });
        window.run_until_parked();

        let recovered = window.update(|_, cx| {
            let view = host.read(cx).view.read(cx);
            (
                view.editor.read(cx).value().to_string(),
                view.submission_notice.clone(),
                view.turns[0].state,
            )
        });
        assert_eq!(
            recovered,
            (
                "original message".to_owned(),
                Some(UNADMITTED_SEND_NOTICE.to_owned()),
                HostConversationTurnState::Failed,
            )
        );
    }
}
