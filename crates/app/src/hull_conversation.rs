//! Host-scoped plain-text chat with durable turns and no project capabilities.

mod composer;
mod find;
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
    spinner::Spinner,
    tooltip::Tooltip,
};
use hull_core::CommandId;
use hull_runtime::{
    HostConversationStreamEvent, HostConversationSubmission, HostConversationTurn,
    HostConversationTurnRecovery, HostConversationTurnState,
    commands::{CommandDiagnostic, CommandEntry, CommandKind},
};
use tokio_util::sync::CancellationToken;

use crate::shell::runtime_data::RuntimeProjectData;
use crate::{
    components::error_state,
    shell::runtime_data::HullConversationController,
    theme::{
        BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, COMPOSER_ACTION_SIZE, COMPOSER_INPUT_SIZE,
        HULL_CHAT_COMPOSER_LINE_HEIGHT, META_SIZE, SURFACE_RADIUS, TITLE_SIZE,
        Theme, spacing,
    },
};

const APPROX_CHARS_PER_LINE: usize = 72;
const MIN_COMPOSER_LINES: usize = 3;
const MAX_COMPOSER_LINES: usize = 10;
const DRAFT_SAVE_WARNING: &str =
    "Hull could not save this draft. Keep a copy before closing the app.";
const UNADMITTED_SEND_NOTICE: &str =
    "This message was not sent. Its text is saved in the conversation.";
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
    submitted_draft_edit_generation: Option<u64>,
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
    local_errors: HashSet<CommandId>,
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
            command_source: None,
            command_suggestion_state: CommandSuggestionState::Idle,
            command_discovery_generation: 0,
            dismissed_command_generation: None,
            focus,
            turns: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(180.)),
            history_load: HistoryLoad::Loading,
            sending: false,
            draft_save_error: None,
            submission_notice: None,
            submitted_draft: None,
            submitted_draft_edit_generation: None,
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
            local_errors: HashSet::new(),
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
        if self.sending
            || self.streaming_command.is_some()
            || self.history_load != HistoryLoad::Ready
        {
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
        self.submitted_draft_edit_generation = Some(self.composer_edit_generation);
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
        if !self.sending {
            return;
        }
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
            self.apply_completed_turn_effects(command, cx);
        }
        self.submitted_draft = None;
        self.submitted_draft_edit_generation = None;
        self.send_completed_for = None;
        self.stream_reconciling.remove(&command);
        self.stream_unavailable.remove(&command);
        self.local_errors.remove(&command);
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

    fn apply_completed_turn_effects(&mut self, command: CommandId, cx: &mut Context<Self>) {
        if self.completion_effects_for == Some(command) {
            return;
        }
        self.completion_effects_for = Some(command);
        if let (Some(submitted_draft), Some(edit_generation)) = (
            self.submitted_draft.clone(),
            self.submitted_draft_edit_generation,
        ) {
            self.clear_submitted_draft(&submitted_draft, edit_generation, cx);
        }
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
            || !self.local_errors.contains(&command)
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
                let submitted_edit_generation = self.submitted_draft_edit_generation;
                let draft_unchanged = self.editor.read(cx).value().as_str() == submitted_draft
                    && submitted_edit_generation == Some(self.composer_edit_generation);
                self.submission_notice = Some(
                    if draft_unchanged {
                        if let Some(edit_generation) = submitted_edit_generation {
                            self.clear_submitted_draft(submitted_draft, edit_generation, cx);
                        }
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
        self.cancellation = None;
        self.stop_requested_for = None;
        self.stop_failure_for = None;
        match result {
            Ok(submission) => {
                let turn = submission.turn;
                self.local_errors.remove(&command);
                if turn.state == HostConversationTurnState::Pending {
                    self.replace_turn(turn);
                } else {
                    self.accept_settled_turn(command, turn, cx);
                }
            }
            Err(_error) => {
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
                        self.apply_completed_turn_effects(command, cx);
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
                self.local_errors.insert(command);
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

    fn render_find_navigation(
        matches: &[find::ChatFindMatch],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex()
            .gap(px(spacing::XS))
            .child(
                Button::new("hull-find-previous")
                    .accessibility_label("Previous match")
                    .icon(IconName::ChevronUp)
                    .small()
                    .ghost()
                    .tooltip("Previous match")
                    .disabled(matches.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.move_find_match(false, cx))),
            )
            .child(
                Button::new("hull-find-next")
                    .accessibility_label("Next match")
                    .icon(IconName::ChevronDown)
                    .small()
                    .ghost()
                    .tooltip("Next match")
                    .disabled(matches.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.move_find_match(true, cx))),
            )
            .child(
                Button::new("hull-find-close")
                    .accessibility_label("Close find")
                    .icon(IconName::Close)
                    .small()
                    .ghost()
                    .tooltip("Close find")
                    .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
            )
    }

    fn render_find_toolbar(
        &self,
        theme: &Theme,
        matches: &[find::ChatFindMatch],
        active_index: Option<usize>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let query_is_empty = self.find_input.read(cx).value().trim().is_empty();
        let (count, history_status) = find_toolbar_feedback(
            self.history_load,
            query_is_empty,
            matches.len(),
            active_index,
        );

        div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .px(px(spacing::LG))
            .pt(px(spacing::SM))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.find_input).w_full()),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(if count.starts_with("0 of") {
                                theme.text_muted
                            } else {
                                theme.text_faint
                            })
                            .child(count),
                    )
                    .child(Self::render_find_navigation(matches, cx)),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(history_status),
            )
    }

    fn render_messages(
        &self,
        theme: &Theme,
        find_matches: &[find::ChatFindMatch],
        active_find_match: Option<usize>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let turns = self.turns.clone();
        let theme = *theme;
        let weak = cx.entity().downgrade();
        let find_matches = find_matches.to_vec();
        let copied_command = self.copied_command;
        let sending = self.sending;
        let composer_has_draft = !self.editor.read(cx).value().is_empty();
        let partial_text = self.partial_text.clone();
        let local_errors = self.local_errors.clone();
        let stream_unavailable = self.stream_unavailable.clone();
        let stream_reconciling = self.stream_reconciling.clone();
        let streaming_command = self.streaming_command;
        let streaming_text = self.streaming_text.clone();
        let mut messages = div().w_full().flex_1().min_h_0().flex().flex_col().child(
            list(self.list.clone(), move |index, _, _| {
                turns.get(index).map_or_else(
                    || div().into_any(),
                    |turn| {
                        let presentation = TurnPresentation {
                            copied_command,
                            local_errors: &local_errors,
                            stream_unavailable: &stream_unavailable,
                            sending,
                            composer_has_draft,
                            response_text: (turn.state == HostConversationTurnState::Pending
                                && streaming_command == Some(turn.command_id)
                                && !stream_reconciling.contains(&turn.command_id)
                                && !streaming_text.is_empty())
                            .then(|| (streaming_text.clone(), false))
                            .or_else(|| {
                                partial_text
                                    .get(&turn.command_id)
                                    .cloned()
                                    .map(|text| (text, true))
                            })
                            .or_else(|| {
                                (turn.state == HostConversationTurnState::Completed)
                                    .then(|| turn.assistant_text.clone())
                                    .flatten()
                                    .map(|text| (text, false))
                            }),
                        };
                        render_turn(
                            turn,
                            &theme,
                            &weak,
                            presentation,
                            FindPresentation {
                                matches: &find_matches,
                                active_match: active_find_match,
                                turn_index: index,
                            },
                        )
                        .into_any()
                    },
                )
            })
            .w_full()
            .flex_1()
            .min_h_0(),
        );
        if self.history_load == HistoryLoad::Loading {
            messages = messages.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Loading conversation…"),
            );
        }
        if !self.list.is_following_tail() && !self.turns.is_empty() {
            messages = messages.child(
                Button::new("hull-follow-latest")
                    .label("Follow latest")
                    .small()
                    .outline()
                    .on_click(cx.listener(|this, _, _, cx| this.follow_latest(cx))),
            );
        }
        messages
    }

    fn render_empty_state(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let prompts = [
            ("hull-example-capabilities", "What can you help me with?"),
            ("hull-example-general", "Help me think through an idea."),
            ("hull-example-explain", "Explain a topic I am learning."),
        ];
        let chips = prompts.into_iter().fold(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(px(spacing::SM))
                .pt(px(spacing::XL)),
            |row, (id, prompt)| {
                let value = prompt.to_owned();
                row.child(
                    Button::new(id)
                        .accessibility_label(prompt)
                        .outline()
                        .small()
                        .h(px(28.))
                        .flex_shrink_0()
                        .child(prompt)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.editor.update(cx, |editor, editor_cx| {
                                editor.set_value(value.clone(), window, editor_cx);
                            });
                            this.focus_composer(window, cx);
                        })),
                )
            },
        );

        div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(spacing::SM))
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(px(TITLE_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child("Start a conversation with Hull."),
            )
            .child(self.render_composer(theme, cx))
            .child(chips)
    }

    fn render_message_region(
        &self,
        theme: &Theme,
        empty_ready: bool,
        messages: gpui::Div,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .when(empty_ready, |view| {
                view.flex()
                    .justify_center()
                    .items_center()
                    .px(px(spacing::LG))
                    .child(self.render_empty_state(theme, cx))
            })
            .when(!empty_ready, |view| {
                view.flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                        .px(px(spacing::LG))
                        .py(px(spacing::XL))
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::LG))
                        .items_start()
                        .child(messages),
                )
            })
    }
}

fn find_toolbar_feedback(
    history_load: HistoryLoad,
    query_is_empty: bool,
    match_count: usize,
    active_index: Option<usize>,
) -> (String, &'static str) {
    let count = if query_is_empty {
        "Type to search".to_owned()
    } else if let Some(active_index) = active_index {
        format!("{} of {}", active_index + 1, match_count)
    } else {
        format!("0 of {match_count}")
    };
    let status = match (history_load, query_is_empty, active_index.is_none()) {
        (HistoryLoad::Loading, _, true) if !query_is_empty => {
            "No matches yet. History is still loading, so results may be incomplete."
        }
        (HistoryLoad::Loading, _, _) => "History is still loading. Results may be incomplete.",
        (HistoryLoad::Ready, false, true) => "No matches in loaded conversation.",
        (HistoryLoad::Ready, _, _) => "Searching the loaded conversation.",
        (HistoryLoad::Failed, _, true) if !query_is_empty => {
            "No matches in available text. History could not be loaded."
        }
        (HistoryLoad::Failed, _, _) => "History could not be loaded. Results may be incomplete.",
    };
    (count, status)
}

impl Render for HullConversationView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
        let empty_ready = self.turns.is_empty() && self.history_load == HistoryLoad::Ready;
        let find_matches = if self.find_state.is_open() {
            self.search_matches(cx)
        } else {
            Vec::new()
        };
        let active_find_match = self
            .find_state
            .active_match()
            .filter(|_| !find_matches.is_empty())
            .map(|index| index % find_matches.len());
        let messages = self.render_messages(&theme, &find_matches, active_find_match, cx);
        let header = div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .px(px(spacing::LG))
            .pt(px(spacing::XL))
            .child(
                div()
                    .text_size(px(TITLE_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Hull"),
            );
        div()
            .id("hull-conversation")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if !event.is_held
                    && cx
                        .try_global::<crate::keymap::KeymapState>()
                        .is_some_and(|keymap| {
                            crate::keymap::matches_state(
                                event,
                                crate::keymap::ActionId::FindInChat,
                                keymap,
                            )
                        })
                {
                    this.open_find(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key.eq_ignore_ascii_case("escape") && !event.is_held {
                    if this.find_state.is_open() {
                        this.close_find(window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    } else if this.dismiss_command_suggestions(window, cx) {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .bg(theme.bg)
            .child(header)
            .when(self.find_state.is_open(), |view| {
                view.child(self.render_find_toolbar(&theme, &find_matches, active_find_match, cx))
            })
            .child(self.render_message_region(&theme, empty_ready, messages, cx))
            .when(!empty_ready, |view| {
                view.child(
                    div()
                        .w_full()
                        .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" && this.sending {
                                this.stop(cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child(self.render_composer(&theme, cx)),
                )
            })
    }
}

impl Focusable for HullConversationView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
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

#[derive(Clone, Copy)]
struct FindPresentation<'a> {
    matches: &'a [find::ChatFindMatch],
    active_match: Option<usize>,
    turn_index: usize,
}

struct TurnPresentation<'a> {
    copied_command: Option<CommandId>,
    local_errors: &'a HashSet<CommandId>,
    stream_unavailable: &'a HashSet<CommandId>,
    sending: bool,
    composer_has_draft: bool,
    response_text: Option<(String, bool)>,
}

fn render_turn(
    turn: &HostConversationTurn,
    theme: &Theme,
    weak: &gpui::WeakEntity<HullConversationView>,
    presentation: TurnPresentation<'_>,
    find_presentation: FindPresentation<'_>,
) -> gpui::Div {
    let command = turn.command_id;
    let copied = presentation.copied_command == Some(command);
    let local_error = presentation.local_errors.contains(&command);
    let retry_status = local_error || presentation.stream_unavailable.contains(&command);
    let sending = presentation.sending;
    let composer_has_draft = presentation.composer_has_draft;
    let user_highlights = find::highlight_styles(
        find_presentation.matches,
        find_presentation.active_match,
        find_presentation.turn_index,
        find::ChatFindTarget::User,
        theme,
    );
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(
            div().w_full().flex().justify_end().child(
                div()
                    .max_w(px(520.))
                    .rounded(px(SURFACE_RADIUS))
                    .bg(theme.surface)
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text)
                    .child(find::render_text(turn.user_text.clone(), user_highlights)),
            ),
        )
        .when_some(presentation.response_text, |this, response| {
            this.child(render_response(
                turn,
                theme,
                weak,
                copied,
                response,
                find_presentation,
            ))
        })
        .when_some(
            render_turn_status(
                turn,
                theme,
                weak,
                local_error,
                retry_status,
                sending,
                composer_has_draft,
            ),
            gpui::ParentElement::child,
        )
}

fn render_response(
    turn: &HostConversationTurn,
    theme: &Theme,
    weak: &gpui::WeakEntity<HullConversationView>,
    copied: bool,
    (text, unconfirmed): (String, bool),
    find_presentation: FindPresentation<'_>,
) -> gpui::Div {
    let command = turn.command_id;
    let assistant_highlights = find::highlight_styles(
        find_presentation.matches,
        find_presentation.active_match,
        find_presentation.turn_index,
        find::ChatFindTarget::Assistant,
        theme,
    );
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .when(unconfirmed, |this| {
            this.child(
                div()
                    .id(format!("hull-unconfirmed-partial-{command}"))
                    .debug_selector(|| format!("hull-unconfirmed-partial-{command}"))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Unconfirmed partial reply"),
            )
        })
        .child(
            div()
                .w_full()
                .text_size(px(BODY_SIZE))
                .text_color(if unconfirmed {
                    theme.text_muted
                } else {
                    theme.text
                })
                .child(if assistant_highlights.is_empty() {
                    crate::components::markdown_text(
                        format!("hull-reply-{command}"),
                        text.clone(),
                        theme,
                        unconfirmed,
                    )
                    .into_any_element()
                } else {
                    find::render_text(text.clone(), assistant_highlights)
                }),
        )
        .when(
            !unconfirmed && turn.state == HostConversationTurnState::Completed,
            |this| {
                this.child(div().w_full().flex().justify_end().child(
                    crate::components::copy_button(
                        format!("hull-copy-{command}"),
                        "Copy reply".to_owned(),
                        text.clone(),
                        copied,
                        theme,
                        {
                            let weak = weak.clone();
                            move |_, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.show_copied(command, cx);
                                });
                            }
                        },
                    ),
                ))
            },
        )
}

#[allow(clippy::too_many_lines, clippy::fn_params_excessive_bools)]
fn render_turn_status(
    turn: &HostConversationTurn,
    theme: &Theme,
    weak: &gpui::WeakEntity<HullConversationView>,
    local_error: bool,
    retry_status: bool,
    sending: bool,
    composer_has_draft: bool,
) -> Option<gpui::Div> {
    let retry_selector = format!("hull-refresh-status-{}", turn.command_id);
    let has_status = turn.state == HostConversationTurnState::Pending
        || retry_status
        || turn.state == HostConversationTurnState::Uncertain
        || turn.state == HostConversationTurnState::Failed;
    if !has_status {
        return None;
    }

    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .when(
                turn.state == HostConversationTurnState::Pending && !local_error,
                |this| {
                    this.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(spacing::XS))
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(Spinner::new().small().color(theme.text_muted.into()))
                            .child("Waiting for a reply…"),
                    )
                },
            )
            .when(retry_status, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XS))
                        .child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.status_waiting)
                                .child("Could not confirm the reply. This message was not resent."),
                        )
                        .child(
                            Button::new(retry_selector.clone())
                                .debug_selector({
                                    let retry_selector = retry_selector.clone();
                                    move || retry_selector.clone()
                                })
                                .label("Check again")
                                .small()
                                .ghost()
                                .on_click({
                                    let weak = weak.clone();
                                    move |_, _, cx| {
                                        let _ = weak.update(cx, |view, cx| {
                                            view.retry_stream_status(cx);
                                        });
                                    }
                                }),
                        ),
                )
            })
            .when(turn.state == HostConversationTurnState::Uncertain, |this| {
                this.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.status_waiting)
                        .child("Could not confirm the reply. This message was not resent."),
                )
            })
            .when(turn.state == HostConversationTurnState::Failed, |this| {
                this.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.status_error)
                        .child(
                            turn.failure
                                .clone()
                                .unwrap_or_else(|| "Could not complete the reply.".to_owned()),
                        ),
                )
                .when(is_editable_unadmitted_turn(turn), |this| {
                    let command = turn.command_id;
                    let edit_selector = format!("hull-edit-retry-{command}");
                    let message_preview = turn.user_text.chars().take(40).collect::<String>();
                    let disabled_reason = if sending {
                        Some("Wait for the current message to finish sending.")
                    } else if composer_has_draft {
                        Some("Finish or clear your draft first.")
                    } else {
                        None
                    };
                    this.child(
                        Button::new(edit_selector.clone())
                            .debug_selector({
                                let edit_selector = edit_selector.clone();
                                move || edit_selector.clone()
                            })
                            .label("Edit and retry")
                            .accessibility_label(format!("Edit and retry: {message_preview}"))
                            .small()
                            .ghost()
                            .disabled(disabled_reason.is_some())
                            .tooltip(
                                disabled_reason
                                    .unwrap_or("Load into the composer. Choose Send when ready."),
                            )
                            .on_click({
                                let weak = weak.clone();
                                move |_, window, cx| {
                                    let _ = weak.update(cx, |view, cx| {
                                        view.edit_unadmitted_turn(command, window, cx);
                                    });
                                }
                            }),
                    )
                })
            }),
    )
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
    fn failed_turn_partial_is_labeled_and_has_no_copy_action(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let root = tempfile::tempdir().expect("isolated chat data directory");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test Runtime executor starts");
        let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
        let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![])
            .expect("test Runtime starts");
        let controller = HullConversationController::new(runtime, executor.handle().clone());
        let command = CommandId::new();
        let copy_id: &'static str = Box::leak(format!("hull-copy-{command}").into_boxed_str());
        let partial_id: &'static str =
            Box::leak(format!("hull-unconfirmed-partial-{command}").into_boxed_str());
        let (host, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
            view.update(cx, |view, _| {
                drop(view.load_task.take());
                view.history_load = HistoryLoad::Ready;
                view.turns.push(HostConversationTurn {
                    command_id: command,
                    user_text: "hi".into(),
                    assistant_text: None,
                    state: HostConversationTurnState::Failed,
                    failure: Some("Provider request failed".into()),
                });
                view.partial_text
                    .insert(command, "partial output".to_owned());
                view.list.splice(0..0, 1);
            });
            ConversationHost { view }
        });

        window.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(800.)));
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds(partial_id).is_some());
        assert!(window.debug_bounds(copy_id).is_none());
        assert!(window.update(|_, cx| {
            host.read(cx)
                .view
                .read(cx)
                .partial_text
                .contains_key(&command)
        }));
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

        window.update(|_, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                drop(view.load_task.take());
                view.history_load = HistoryLoad::Ready;
                view.stream_generation = 1;
                view.streaming_command = Some(command);
                view.sending = true;
                view.cancellation = Some(cancellation.clone());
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
        }));
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("hull-chat-stopping").is_none());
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
                && view.local_errors.contains(&command)
                && view.stream_reconciling.contains(&command)
        }));
        window.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(800.)));
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("hull-chat-stop-failure").is_some());
        assert!(window.debug_bounds(retry_id).is_some());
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
                    editor.set_value("first message", window, cx);
                });
                view.submitted_draft_edit_generation = Some(view.composer_edit_generation);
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
                view.local_errors.contains(&first),
            )
        });
        assert_eq!(first_state, (String::new(), true, false));
    }

    #[gpui::test]
    fn terminal_completion_effects_do_not_repeat_after_the_user_reads(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();

        for late_success in [false, true] {
            let command = CommandId::new();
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
                    view.active = false;
                    view.submitted_draft = Some("submitted draft".to_owned());
                    view.editor.update(cx, |editor, cx| {
                        editor.set_value("submitted draft", window, cx);
                    });
                    view.submitted_draft_edit_generation = Some(view.composer_edit_generation);
                    view.turns.push(HostConversationTurn {
                        command_id: command,
                        user_text: "submitted draft".to_owned(),
                        assistant_text: None,
                        state: HostConversationTurnState::Pending,
                        failure: None,
                    });
                    view.list.splice(0..0, 1);
                });

                entity.update(cx, |view, cx| {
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
            assert!(window.update(|_, cx| host.read(cx).view.read(cx).unread));

            window.update(|_, cx| {
                let entity = host.read(cx).view.clone();
                entity.update(cx, |view, cx| view.set_active(true, cx));
                entity.update(cx, |view, cx| view.set_active(false, cx));
            });
            assert!(!window.update(|_, cx| host.read(cx).view.read(cx).unread));
            window.update(|_, cx| {
                let entity = host.read(cx).view.clone();
                entity.update(cx, |view, cx| {
                    let submission = HostConversationSubmission {
                        turn: HostConversationTurn {
                            command_id: command,
                            user_text: "submitted draft".to_owned(),
                            assistant_text: Some("completed reply".to_owned()),
                            state: HostConversationTurnState::Completed,
                            failure: None,
                        },
                        admitted_new: true,
                    };
                    let result = if late_success {
                        Ok(submission)
                    } else {
                        Err(hull_runtime::RuntimeError::StoreWorkerFailed)
                    };
                    view.apply_submission(result, command, 1, cx);
                });
            });

            let final_state = window.update(|_, cx| {
                let view = host.read(cx).view.read(cx);
                (view.unread, view.completion_effects_for, view.sending)
            });
            assert_eq!(final_state, (false, Some(command), false));
        }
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
                view.submitted_draft_edit_generation = Some(view.composer_edit_generation);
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
                view.local_errors.contains(&command),
                view.streaming_command,
            )
        });
        assert_eq!(settled, ("newer draft".to_owned(), true, false, None));
    }

    #[gpui::test]
    fn late_history_completion_after_send_error_clears_submitted_draft_and_sets_unread(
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
                    editor.set_value("submitted draft", window, cx);
                });
                view.submitted_draft_edit_generation = Some(view.composer_edit_generation);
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
                let history = HostConversationTurn {
                    command_id: command,
                    user_text: "submitted draft".to_owned(),
                    assistant_text: Some("completed reply".to_owned()),
                    state: HostConversationTurnState::Completed,
                    failure: None,
                };
                assert!(matches!(
                    view.apply_history_action(command, 1, reduce_history(Ok(Some(history))), cx,),
                    ReconcileResult::Settled
                ));
            });
        });
        window.run_until_parked();

        let settled = window.update(|_, cx| {
            let view = host.read(cx).view.read(cx);
            (
                view.editor.read(cx).value().to_string(),
                view.unread,
                view.local_errors.contains(&command),
                view.streaming_command,
            )
        });
        assert_eq!(settled, (String::new(), true, false, None));
    }

    #[gpui::test]
    fn late_send_error_preserves_draft_changed_before_deferred_clear(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();
        let (host, window) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
            ConversationHost { view }
        });
        let second = CommandId::new();
        window.update(|window, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                view.history_load = HistoryLoad::Ready;
                view.stream_generation = 2;
                view.sending = true;
                view.active = false;
                view.unread = false;
                view.submitted_draft = Some("second message".to_owned());
                view.editor.update(cx, |editor, cx| {
                    editor.set_value("second message", window, cx);
                });
                view.submitted_draft_edit_generation = Some(view.composer_edit_generation);
                let editor = view.editor.clone();
                let window_handle = view.window_handle;
                cx.defer(move |cx| {
                    let _ = window_handle.update(cx, |_, window, cx| {
                        editor.update(cx, |editor, cx| {
                            editor.set_value("newer draft", window, cx);
                        });
                    });
                });
                view.draft_save_error = Some(DRAFT_SAVE_WARNING.to_owned());
                view.turns.push(HostConversationTurn {
                    command_id: second,
                    user_text: "second message".into(),
                    assistant_text: Some("second reply".into()),
                    state: HostConversationTurnState::Completed,
                    failure: None,
                });
                view.apply_submission(
                    Err(hull_runtime::RuntimeError::StoreWorkerFailed),
                    second,
                    2,
                    cx,
                );
            });
        });
        window.run_until_parked();
        let second_state = window.update(|_, cx| {
            let view = host.read(cx).view.read(cx);
            (
                view.editor.read(cx).value().to_string(),
                view.unread,
                view.draft_save_error.clone(),
                view.local_errors.contains(&second),
            )
        });
        assert_eq!(
            second_state,
            (
                "newer draft".to_owned(),
                true,
                Some(DRAFT_SAVE_WARNING.to_owned()),
                false,
            )
        );
    }

    #[gpui::test]
    fn same_text_retype_before_completion_survives_draft_clear(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();
        let command = CommandId::new();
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
                view.submitted_draft = Some("same message".to_owned());
                view.editor.update(cx, |editor, cx| {
                    editor.set_value("same message", window, cx);
                });
                view.submitted_draft_edit_generation = Some(view.composer_edit_generation);
                view.focus_composer(window, cx);
                view.turns.push(HostConversationTurn {
                    command_id: command,
                    user_text: "same message".to_owned(),
                    assistant_text: None,
                    state: HostConversationTurnState::Pending,
                    failure: None,
                });
                view.list.splice(0..0, 1);
            });
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.simulate_keystrokes("cmd-a backspace");
        window.simulate_input("same message");
        let edit_generation = window.update(|window, cx| {
            let view = host.read(cx).view.read(cx);
            assert!(view.editor.read(cx).focus_handle(cx).is_focused(window));
            assert_eq!(view.editor.read(cx).value().as_str(), "same message");
            let submitted_generation = view
                .submitted_draft_edit_generation
                .expect("submitted draft should have an edit generation");
            assert!(view.composer_edit_generation > submitted_generation);
            view.composer_edit_generation
        });

        window.update(|_, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                let disposition = view.apply_stream_event(
                    command,
                    1,
                    HostConversationStreamEvent {
                        command_id: command,
                        sequence: 1,
                        update: hull_runtime::HostConversationStreamUpdate::TurnSettled(
                            HostConversationTurn {
                                command_id: command,
                                user_text: "same message".to_owned(),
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

        let final_state = window.update(|_, cx| {
            let view = host.read(cx).view.read(cx);
            (
                view.editor.read(cx).value().to_string(),
                view.composer_edit_generation,
                view.completion_effects_for,
            )
        });
        assert_eq!(final_state.0, "same message");
        assert_eq!(final_state.1, edit_generation);
        assert_eq!(final_state.2, Some(command));
    }

    #[gpui::test]
    fn same_text_ime_preedit_survives_completion_draft_clear(test_cx: &mut gpui::TestAppContext) {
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
                view.submitted_draft = Some("same message".to_owned());
                view.editor.update(cx, |editor, cx| {
                    editor.set_value("same message", window, cx);
                });
                view.submitted_draft_edit_generation = Some(view.composer_edit_generation);
                view.focus_composer(window, cx);
                view.turns.push(HostConversationTurn {
                    command_id: command,
                    user_text: "same message".to_owned(),
                    assistant_text: None,
                    state: HostConversationTurnState::Pending,
                    failure: None,
                });
                view.list.splice(0..0, 1);
            });
        });
        window.update(|window, cx| window.draw(cx).clear(cx));

        let (preedit_value, preedit_range, edit_generation) = window.update(|window, cx| {
            let view = host.read(cx).view.read(cx);
            let edit_generation = view.composer_edit_generation;
            let editor = view.editor.clone();
            let (value, marked_range) = editor.update(cx, |editor, cx| {
                gpui::EntityInputHandler::replace_and_mark_text_in_range(
                    editor,
                    Some(0..12),
                    "same message",
                    Some(12..12),
                    window,
                    cx,
                );
                (
                    editor.value().to_string(),
                    gpui::EntityInputHandler::marked_text_range(editor, window, cx),
                )
            });
            (value, marked_range, edit_generation)
        });
        assert_eq!(preedit_value, "same message");
        assert_eq!(preedit_range, Some(0..12));
        assert_eq!(edit_generation, 0);

        window.update(|_, cx| {
            let entity = host.read(cx).view.clone();
            entity.update(cx, |view, cx| {
                let disposition = view.apply_stream_event(
                    command,
                    1,
                    HostConversationStreamEvent {
                        command_id: command,
                        sequence: 1,
                        update: hull_runtime::HostConversationStreamUpdate::TurnSettled(
                            HostConversationTurn {
                                command_id: command,
                                user_text: "same message".to_owned(),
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

        let final_state = window.update(|window, cx| {
            let view = host.read(cx).view.read(cx);
            let edit_generation = view.composer_edit_generation;
            let completion_effects_for = view.completion_effects_for;
            let editor = view.editor.clone();
            let (value, marked_range) = editor.update(cx, |editor, cx| {
                (
                    editor.value().to_string(),
                    gpui::EntityInputHandler::marked_text_range(editor, window, cx),
                )
            });
            (value, marked_range, edit_generation, completion_effects_for)
        });
        assert_eq!(final_state.0, "same message");
        assert_eq!(final_state.1, Some(0..12));
        assert_eq!(final_state.2, edit_generation);
        assert_eq!(final_state.3, Some(command));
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
                view.submitted_draft_edit_generation = Some(view.composer_edit_generation);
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
    fn rejected_send_keeps_original_visible_when_draft_was_edited_or_cleared(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let (_root, _executor, controller) = test_controller();

        for current_draft in ["newer draft", ""] {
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
                    view.submitted_draft_edit_generation = Some(view.composer_edit_generation);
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
    fn durable_unadmitted_turn_clears_only_the_matching_draft(test_cx: &mut gpui::TestAppContext) {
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
                view.submitted_draft_edit_generation = Some(view.composer_edit_generation);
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
                String::new(),
                Some(UNADMITTED_SEND_NOTICE.to_owned()),
                HostConversationTurnState::Failed,
            )
        );
    }

    #[gpui::test]
    fn raced_pending_turn_is_not_reported_as_unsent(test_cx: &mut gpui::TestAppContext) {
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
                view.submitted_draft_edit_generation = Some(view.composer_edit_generation);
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
                        HostConversationTurnRecovery::Existing(HostConversationTurn {
                            command_id: command,
                            user_text: "original message".to_owned(),
                            assistant_text: None,
                            state: HostConversationTurnState::Pending,
                            failure: None,
                        }),
                        "original message",
                        cx,
                    ),
                    ReconcileResult::Pending
                ));
                assert_eq!(view.streaming_command, Some(command));
                assert_eq!(view.turns[0].state, HostConversationTurnState::Pending);
                assert_eq!(view.submission_notice, None);
                assert_eq!(view.editor.read(cx).value().as_str(), "original message");
            });
        });
    }
}
