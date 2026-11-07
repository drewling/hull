//! Bounded, virtualized transcript for one selected seat run.
mod activity;
#[cfg(test)]
mod copy_tests;
mod presentation;
#[cfg(test)]
mod scroll_tests;
mod toolbar;

use gpui::{
    Context, FocusHandle, FollowMode, InteractiveElement, ListAlignment, ListState, Render,
    ScrollHandle, StatefulInteractiveElement, Task, Window, div, list, point, prelude::*, px,
};
use gpui_component::{
    Selectable, Sizable,
    button::{Button, ButtonVariants},
    scroll::ScrollableElement,
};
use hull_core::{
    AttemptId, ContentBlock, Message, Role, RunId, SeatView as RuntimeSeatView, TaskId, ToolCallId,
    ToolResult, TranscriptCursor, ViewAvailability,
};
use hull_runtime::{
    CommandReceipt, RuntimeError, SeatTranscriptRun, TranscriptContentPage, TranscriptMessageBlock,
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio::sync::broadcast;

use self::presentation::{hook_event_summary, message_text, transcript_truncation_notice};
use crate::{
    seat_view::SeatViewTarget,
    shell::runtime_data::{ProjectLoadError, RuntimeProjectData, StartedRun},
    theme::{CHAT_COLUMN_MAX_WIDTH, Theme},
};

const LIST_OVERDRAW: f32 = 180.0;

/// The centred chat column every transcript renders into.
fn chat_column() -> gpui::Div {
    div().w(px(CHAT_COLUMN_MAX_WIDTH)).max_w_full().h_full()
}

pub(crate) struct TranscriptView {
    data: RuntimeProjectData,
    target: SeatViewTarget,
    seat_name: String,
    theme: Theme,
    run: Option<RunId>,
    history_lookup_allowed: bool,
    run_descriptors: Vec<SeatTranscriptRun>,
    loaded_runs: Vec<LoadedTranscriptRun>,
    rows: Vec<TranscriptRow>,
    next_older_run_index: usize,
    history_load_state: TranscriptHistoryLoadState,
    older_run_load_state: OlderRunLoadState,
    pending_run_refresh: Option<RunId>,
    history_reload_pending: bool,
    list: ListState,
    load_task: Option<Task<()>>,
    request_generation: u64,
    error: Option<&'static str>,
    copied_target: Option<TranscriptCopyTarget>,
    copy_generation: u64,
    copy_task: Option<Task<()>>,
    code_scroll_controls: HashMap<TranscriptCopyTarget, TranscriptCodeScrollControl>,
    expanded_message_details: HashSet<TranscriptMessageKey>,
    expanded_tool_calls: HashSet<(TranscriptMessageKey, ToolCallId)>,
    provisional_text: String,
    provisional_attempt: Option<AttemptId>,
    provisional_sequence: u64,
    stream_task: Option<Task<()>>,
    active_run_waiting: bool,
    tool_activity: Option<hull_runtime::ToolActivitySnapshot>,
    tool_activity_task: Option<Task<()>>,
    tool_activity_generation: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum TranscriptPageLoadState {
    #[default]
    NotLoaded,
    LoadingFirstPage,
    Loaded,
    LoadingNextPage,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum TranscriptHistoryLoadState {
    #[default]
    NotLoaded,
    Loading,
    Loaded,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum OlderRunLoadState {
    #[default]
    Idle,
    Loading(RunId),
    Pending,
    Retry,
}

#[derive(Clone)]
struct LoadedTranscriptRun {
    metadata: SeatTranscriptRun,
    descriptor_index: usize,
    next_cursor: Option<TranscriptCursor>,
    page_load_state: TranscriptPageLoadState,
}

#[derive(Clone)]
struct TranscriptRow {
    run: RunId,
    kind: TranscriptRowKind,
}

#[derive(Clone)]
enum TranscriptRowKind {
    Prompt {
        task: TaskId,
        index: usize,
        message: Message,
    },
    Block(TranscriptMessageBlock),
}

impl TranscriptRow {
    fn message(&self) -> &Message {
        match &self.kind {
            TranscriptRowKind::Prompt { message, .. } => message,
            TranscriptRowKind::Block(block) => &block.message,
        }
    }
}

fn transcript_hook_call_ids(rows: &[TranscriptRow]) -> HashSet<ToolCallId> {
    rows.iter()
        .map(TranscriptRow::message)
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolCall(call) if call.name().starts_with("hull_hook.") => {
                Some(call.id())
            }
            _ => None,
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompactionDivider {
    Hidden,
    First,
    /// An earlier compaction in the same run is already on screen.
    Again,
}

fn compaction_divider(rows: &[TranscriptRow], index: usize) -> CompactionDivider {
    if is_duplicate_compaction_divider(rows, index) {
        return CompactionDivider::Hidden;
    }
    let Some(current) = rows.get(index) else {
        return CompactionDivider::First;
    };
    let earlier_compaction = rows[..index].iter().any(|row| {
        row.run == current.run
            && matches!(&row.kind, TranscriptRowKind::Block(block) if block.message.covered_up_to().is_some())
    });
    if earlier_compaction {
        CompactionDivider::Again
    } else {
        CompactionDivider::First
    }
}

fn is_duplicate_compaction_divider(rows: &[TranscriptRow], index: usize) -> bool {
    let Some(current) = rows.get(index) else {
        return false;
    };
    let TranscriptRowKind::Block(current_block) = &current.kind else {
        return false;
    };
    let Some(covered_up_to) = current_block.message.covered_up_to() else {
        return false;
    };
    let Some(previous) = index.checked_sub(1).and_then(|previous| rows.get(previous)) else {
        return false;
    };
    let TranscriptRowKind::Block(previous_block) = &previous.kind else {
        return false;
    };

    previous.run == current.run
        && previous_block.message.covered_up_to() == Some(covered_up_to)
        && previous_block.committed_at == current_block.committed_at
}

#[derive(Default)]
struct TranscriptToolPairs {
    results: HashMap<(RunId, ToolCallId), ToolResult>,
    paired_results: HashSet<(RunId, ToolCallId)>,
}

fn transcript_tool_pairs(rows: &[TranscriptRow]) -> TranscriptToolPairs {
    let mut calls = HashSet::new();
    let mut pairs = TranscriptToolPairs::default();
    for row in rows {
        for block in row.message().content() {
            match block {
                ContentBlock::ToolCall(call) => {
                    calls.insert((row.run, call.id()));
                }
                ContentBlock::ToolResult(result)
                    if calls.contains(&(row.run, result.call_id())) =>
                {
                    let key = (row.run, result.call_id());
                    pairs.paired_results.insert(key);
                    pairs.results.insert(key, result.clone());
                }
                ContentBlock::Text { .. }
                | ContentBlock::Image { .. }
                | ContentBlock::ToolResult(_) => {}
            }
        }
    }
    pairs
}

fn transcript_message_without_paired_results(
    message: &Message,
    run: RunId,
    pairs: &TranscriptToolPairs,
) -> Option<Message> {
    let content = message
        .content()
        .iter()
        .filter(|block| {
            !matches!(block, ContentBlock::ToolResult(result)
                if pairs.paired_results.contains(&(run, result.call_id())))
        })
        .cloned()
        .collect::<Vec<_>>();
    if content.len() == message.content().len() {
        return Some(message.clone());
    }
    if content.is_empty() {
        return None;
    }
    let visible = Message::new(message.id(), message.role(), content);
    Some(match message.covered_up_to() {
        Some(message_id) => visible.with_covered_up_to(message_id),
        None => visible,
    })
}

fn transcript_message_for_display<'a>(
    message: &'a Message,
    hook_call_ids: &HashSet<ToolCallId>,
) -> Option<Cow<'a, Message>> {
    if message.covered_up_to().is_some() {
        return Some(Cow::Borrowed(message));
    }
    if hull_runtime::is_default_seat_system_message(message) {
        return None;
    }
    if message.role() == Role::System && is_internal_hook_system_message(message) {
        return None;
    }
    if message
        .content()
        .iter()
        .all(|block| matches!(block, ContentBlock::Text { .. }))
        && hook_event_summary(message.role(), &message_text(message)).is_some()
    {
        return None;
    }

    let content: Vec<_> = message
        .content()
        .iter()
        .filter(|block| match (message.role(), block) {
            // Keep hook calls for the shared Result card and hide their linked result rows.
            (Role::Tool, ContentBlock::ToolResult(result)) => {
                !hook_call_ids.contains(&result.call_id())
            }
            _ => true,
        })
        .cloned()
        .collect();
    if content.len() == message.content().len() {
        return Some(Cow::Borrowed(message));
    }
    if content.is_empty() {
        return None;
    }
    let display_message = Message::new(message.id(), message.role(), content);
    Some(Cow::Owned(match message.covered_up_to() {
        Some(covered_up_to) => display_message.with_covered_up_to(covered_up_to),
        None => display_message,
    }))
}

fn is_internal_hook_system_message(message: &Message) -> bool {
    if message.role() != Role::System {
        return false;
    }
    let text = message_text(message);
    text.starts_with("hull_hook.")
        || text.starts_with("Hook diagnostic from ")
        || text.starts_with("Hook configuration diagnostic from ")
}

fn transcript_blocks_without_repeated_hook_configuration_diagnostics(
    run: RunId,
    existing_rows: &[TranscriptRow],
    blocks: Vec<TranscriptMessageBlock>,
) -> Vec<TranscriptMessageBlock> {
    let mut seen = existing_rows
        .iter()
        .filter(|row| row.run == run)
        .filter_map(|row| match &row.kind {
            TranscriptRowKind::Prompt { .. } => None,
            TranscriptRowKind::Block(block) => hook_configuration_diagnostic(&block.message),
        })
        .collect::<HashSet<_>>();

    blocks
        .into_iter()
        .filter(|block| {
            hook_configuration_diagnostic(&block.message)
                .is_none_or(|diagnostic| seen.insert(diagnostic))
        })
        .collect()
}

fn merge_run_descriptor(
    existing: &SeatTranscriptRun,
    refreshed: &SeatTranscriptRun,
) -> SeatTranscriptRun {
    let mut merged = refreshed.clone();
    if merged.run == existing.run && merged.task == existing.task && merged.user_messages.is_empty()
    {
        merged.user_messages.clone_from(&existing.user_messages);
    }
    merged
}

fn run_metadata_with_authored_message(
    run: RunId,
    task: TaskId,
    authored_message: Option<Message>,
) -> SeatTranscriptRun {
    SeatTranscriptRun {
        run,
        task,
        user_messages: authored_message
            .filter(|message| message.role() == Role::User)
            .into_iter()
            .collect(),
    }
}

fn hook_configuration_diagnostic(message: &Message) -> Option<String> {
    if message.role() != Role::System {
        return None;
    }

    let text = message_text(message);
    text.starts_with("Hook configuration diagnostic from ")
        .then_some(text)
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum TranscriptMessageKey {
    Prompt {
        run: RunId,
        task: TaskId,
        index: usize,
    },
    Block {
        run: RunId,
        sequence: u64,
    },
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum TranscriptCopyTarget {
    Message(TranscriptMessageKey),
    Code {
        message: TranscriptMessageKey,
        index: usize,
    },
}

impl TranscriptMessageKey {
    fn run(self) -> RunId {
        match self {
            Self::Prompt { run, .. } | Self::Block { run, .. } => run,
        }
    }

    fn suffix(self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }
}

impl TranscriptCopyTarget {
    fn run(self) -> RunId {
        match self {
            Self::Message(message) | Self::Code { message, .. } => message.run(),
        }
    }
}

#[derive(Clone)]
struct TranscriptCodeScrollControl {
    scroll: ScrollHandle,
    focus: FocusHandle,
}

impl TranscriptPageLoadState {
    fn is_loading(self) -> bool {
        matches!(self, Self::LoadingFirstPage | Self::LoadingNextPage)
    }

    fn first_page_loaded(self) -> bool {
        matches!(self, Self::Loaded | Self::LoadingNextPage)
    }

    fn begin_loading(self) -> Self {
        if self.first_page_loaded() {
            Self::LoadingNextPage
        } else {
            Self::LoadingFirstPage
        }
    }
}

impl TranscriptView {
    #[allow(clippy::needless_pass_by_value)] // Matches the shared SeatView child contract.
    pub(crate) fn new(
        data: RuntimeProjectData,
        target: SeatViewTarget,
        seat: RuntimeSeatView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let selection_matches = selection_matches(data.project(), target, &seat);
        let run = selection_matches.then(|| current_run(&seat)).flatten();
        let history_lookup_allowed = selection_matches;
        let mut view = Self {
            data,
            target,
            seat_name: seat.display_name.clone(),
            theme: Theme::for_appearance(
                crate::theme::effective_appearance(window.appearance()),
                crate::shell::current_increase_contrast(),
            ),
            run,
            history_lookup_allowed,
            run_descriptors: Vec::new(),
            loaded_runs: Vec::new(),
            rows: Vec::new(),
            next_older_run_index: 0,
            history_load_state: TranscriptHistoryLoadState::NotLoaded,
            older_run_load_state: OlderRunLoadState::Idle,
            pending_run_refresh: None,
            history_reload_pending: false,
            list: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW)),
            load_task: None,
            request_generation: 0,
            error: (!selection_matches)
                .then_some("Selected seat data does not match this transcript."),
            copied_target: None,
            copy_generation: 0,
            copy_task: None,
            code_scroll_controls: HashMap::new(),
            expanded_message_details: HashSet::new(),
            expanded_tool_calls: HashSet::new(),
            provisional_text: String::new(),
            provisional_attempt: None,
            provisional_sequence: 0,
            stream_task: None,
            active_run_waiting: false,
            tool_activity: None,
            tool_activity_task: None,
            tool_activity_generation: 0,
        };
        view.list.set_follow_mode(FollowMode::Tail);
        let weak = cx.entity().downgrade();
        view.list.set_scroll_handler(move |event, _, cx| {
            // Runs are newest first, so older runs come after the visible history.
            if event.visible_range.end >= event.count {
                // ListState invokes this while its RefCell is mutably borrowed. Loading an older
                // run can splice the same state, so defer the update until the callback returns.
                let weak = weak.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, TranscriptView::request_older_run);
                });
            }
        });
        view.load_history(cx);
        view
    }

    #[allow(clippy::needless_pass_by_value)] // Matches the shared SeatView child contract.
    pub(crate) fn set_target(
        &mut self,
        data: RuntimeProjectData,
        target: SeatViewTarget,
        seat: RuntimeSeatView,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selection_matches = selection_matches(data.project(), target, &seat);
        let run = selection_matches.then(|| current_run(&seat)).flatten();
        let history_lookup_allowed = selection_matches;
        if selection_matches
            && self.target == target
            && self.run == run
            && self.history_lookup_allowed == history_lookup_allowed
        {
            self.data = data;
            self.seat_name = seat.display_name;
            return;
        }

        self.request_generation = self.request_generation.wrapping_add(1);
        self.load_task = None;
        self.copied_target = None;
        self.copy_task = None;
        self.copy_generation = self.copy_generation.wrapping_add(1);
        self.code_scroll_controls.clear();
        self.expanded_message_details.clear();
        self.expanded_tool_calls.clear();
        self.data = data;
        self.target = target;
        self.seat_name = seat.display_name;
        self.run = run;
        self.history_lookup_allowed = history_lookup_allowed;
        self.run_descriptors.clear();
        self.loaded_runs.clear();
        self.rows.clear();
        self.next_older_run_index = 0;
        self.history_load_state = TranscriptHistoryLoadState::NotLoaded;
        self.older_run_load_state = OlderRunLoadState::Idle;
        self.pending_run_refresh = None;
        self.history_reload_pending = false;
        self.list.reset(0);
        self.list.set_follow_mode(FollowMode::Tail);
        self.error =
            (!selection_matches).then_some("Selected seat data does not match this transcript.");
        self.provisional_text.clear();
        self.provisional_attempt = None;
        self.provisional_sequence = 0;
        self.stream_task = None;
        self.code_scroll_controls.clear();
        self.active_run_waiting = false;
        self.tool_activity = None;
        self.tool_activity_task = None;
        self.tool_activity_generation = self.tool_activity_generation.wrapping_add(1);
        self.load_history(cx);
        cx.notify();
    }

    pub(crate) fn set_theme(&mut self, theme: &Theme, cx: &mut Context<Self>) {
        self.theme = *theme;
        cx.notify();
    }

    pub(crate) fn attach_started_run(
        &mut self,
        started: StartedRun,
        authored_message: Option<Message>,
        cx: &mut Context<Self>,
    ) {
        if started.project != self.target.project || started.owner != self.target.seat {
            return;
        }
        let initial_activity = started
            .tool_activity
            .as_ref()
            .map(|activity| activity.snapshot().clone())
            .filter(|activity| activity.run == started.run);
        let initial_attempt = initial_activity
            .as_ref()
            .map_or(started.attempt, |activity| activity.attempt);
        self.reset_for_started_run(
            &started,
            authored_message,
            initial_activity,
            initial_attempt,
            cx,
        );
        let target = self.target;
        let run = started.run;
        let activity_generation = self.tool_activity_generation;
        let mut activity = started.tool_activity;
        let provisional_activity = activity
            .as_mut()
            .filter(|activity| activity.snapshot().run == run)
            .map(|activity| activity.receiver_mut().clone());
        if let Some(activity) = activity {
            self.watch_tool_activity(activity, target, run, activity_generation, cx);
        }
        self.watch_run_stream(
            started.provisional,
            started.completion,
            provisional_activity,
            target,
            run,
            cx,
        );
        cx.notify();
    }

    fn reset_for_started_run(
        &mut self,
        started: &StartedRun,
        authored_message: Option<Message>,
        initial_activity: Option<hull_runtime::ToolActivitySnapshot>,
        initial_attempt: AttemptId,
        cx: &mut Context<Self>,
    ) {
        self.request_generation = self.request_generation.wrapping_add(1);
        self.load_task = None;
        self.run = Some(started.run);
        self.history_lookup_allowed = true;
        self.older_run_load_state = OlderRunLoadState::Idle;
        self.pending_run_refresh = None;
        self.history_reload_pending = false;
        self.remove_run(started.run);
        let metadata =
            run_metadata_with_authored_message(started.run, started.task, authored_message);
        let mut descriptors = Vec::with_capacity(self.run_descriptors.len() + 1);
        descriptors.push(metadata.clone());
        descriptors.extend(
            self.run_descriptors
                .iter()
                .filter(|descriptor| descriptor.run != started.run)
                .cloned(),
        );
        self.run_descriptors = descriptors;
        self.loaded_runs.push(LoadedTranscriptRun {
            metadata,
            descriptor_index: 0,
            next_cursor: None,
            page_load_state: TranscriptPageLoadState::NotLoaded,
        });
        for loaded in &mut self.loaded_runs {
            if loaded.metadata.run != started.run {
                loaded.descriptor_index = loaded.descriptor_index.saturating_add(1);
            }
        }
        self.loaded_runs
            .sort_by_key(|loaded| loaded.descriptor_index);
        self.reorder_run_rows();
        self.recalculate_loaded_run_count();
        self.error = None;
        self.copied_target = None;
        self.copy_task = None;
        self.copy_generation = self.copy_generation.wrapping_add(1);
        self.provisional_text.clear();
        self.provisional_attempt = Some(initial_attempt);
        self.provisional_sequence = 0;
        self.tool_activity_generation = self.tool_activity_generation.wrapping_add(1);
        self.tool_activity_task = None;
        self.tool_activity = initial_activity;
        self.active_run_waiting = self
            .tool_activity
            .as_ref()
            .is_some_and(|activity| activity.phase != hull_runtime::ToolActivityPhase::Finished);
        self.history_load_state = TranscriptHistoryLoadState::NotLoaded;
        self.load_history(cx);
    }

    fn watch_run_stream(
        &mut self,
        mut provisional: broadcast::Receiver<hull_runtime::ProvisionalOutput>,
        mut completion: tokio::sync::oneshot::Receiver<Result<CommandReceipt, RuntimeError>>,
        provisional_activity: Option<
            tokio::sync::watch::Receiver<hull_runtime::ToolActivitySnapshot>,
        >,
        target: SeatViewTarget,
        run: RunId,
        cx: &mut Context<Self>,
    ) {
        self.stream_task = Some(cx.spawn(async move |this, cx| loop {
            tokio::select! {
                event = provisional.recv() => match event {
                    Ok(event) => {
                        let activity_attempt = provisional_activity.as_ref().and_then(|activity| {
                            if activity.is_closed() {
                                return None;
                            }
                            let snapshot = activity.borrow();
                            (snapshot.run == run).then_some(snapshot.attempt)
                        });
                        let event_run_matches = event.run == run;
                        let _ = this.update(cx, |this, cx| {
                            this.apply_provisional_event(
                                target,
                                run,
                                event_run_matches,
                                activity_attempt,
                                &event,
                                cx,
                            );
                        });
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let _ = this.update(cx, |this, cx| {
                            this.recover_after_stream_lag(target, run, cx);
                        });
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        let _ = this.update(cx, |this, cx| {
                            this.close_run_stream(target, run, cx);
                        });
                        break;
                    },
                },
                result = &mut completion => {
                    let _result: Result<Result<CommandReceipt, RuntimeError>, _> = result;
                    let _ = this.update(cx, |this, cx| {
                        this.finish_run_stream(target, run, cx);
                    });
                    break;
                }
            }
        }));
    }

    fn apply_provisional_event(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        event_run_matches: bool,
        active_attempt: Option<AttemptId>,
        event: &hull_runtime::ProvisionalOutput,
        cx: &mut Context<Self>,
    ) {
        if self.target != target || self.run != Some(run) {
            return;
        }
        if !append_provisional_output(
            &mut self.provisional_text,
            &mut self.provisional_attempt,
            &mut self.provisional_sequence,
            ProvisionalOutputEvent {
                run_matches: event_run_matches,
                active_attempt,
                attempt: event.attempt,
                sequence: event.sequence,
                delta: &event.text,
            },
        ) {
            return;
        }
        if !event.text.is_empty() {
            self.active_run_waiting = false;
        }
        cx.notify();
    }

    fn recover_after_stream_lag(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        cx: &mut Context<Self>,
    ) {
        if self.target != target || self.run != Some(run) {
            return;
        }
        self.provisional_text.clear();
        self.provisional_attempt = None;
        self.provisional_sequence = 0;
        self.active_run_waiting = false;
        self.tool_activity = None;
        self.tool_activity_task = None;
        self.tool_activity_generation = self.tool_activity_generation.wrapping_add(1);
        self.refresh_run_content(run, cx);
    }

    fn close_run_stream(&mut self, target: SeatViewTarget, run: RunId, cx: &mut Context<Self>) {
        if self.target == target && self.run == Some(run) {
            self.active_run_waiting = false;
            self.provisional_attempt = None;
            self.tool_activity = None;
            self.tool_activity_task = None;
            self.tool_activity_generation = self.tool_activity_generation.wrapping_add(1);
            cx.notify();
        }
    }

    fn finish_run_stream(&mut self, target: SeatViewTarget, run: RunId, cx: &mut Context<Self>) {
        if self.target != target || self.run != Some(run) {
            return;
        }
        self.active_run_waiting = false;
        self.tool_activity = None;
        self.tool_activity_task = None;
        self.tool_activity_generation = self.tool_activity_generation.wrapping_add(1);
        self.provisional_text.clear();
        self.provisional_attempt = None;
        self.refresh_run_content(run, cx);
    }

    fn load_history(&mut self, cx: &mut Context<Self>) {
        if !self.history_lookup_allowed
            || self.history_load_state == TranscriptHistoryLoadState::Loading
        {
            return;
        }
        let target = self.target;
        let request_generation = self.request_generation;
        let data = self.data.clone();
        self.history_load_state = TranscriptHistoryLoadState::Loading;
        self.error = None;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_seat_transcript_runs(target.seat).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target || this.request_generation != request_generation {
                    return;
                }
                this.load_task = None;
                match result {
                    Ok(descriptors) => {
                        this.apply_run_descriptors(descriptors, cx);
                        let selected = this
                            .run
                            .filter(|run| {
                                this.loaded_runs
                                    .iter()
                                    .any(|loaded| loaded.metadata.run == *run)
                            })
                            .or_else(|| this.run_descriptors.first().map(|item| item.run));
                        if let Some(run) = selected {
                            this.run = Some(run);
                            if !this
                                .loaded_runs
                                .iter()
                                .any(|loaded| loaded.metadata.run == run)
                                && let Some(metadata) = this
                                    .run_descriptors
                                    .iter()
                                    .find(|item| item.run == run)
                                    .cloned()
                            {
                                let index = this.loaded_runs.len();
                                this.insert_loaded_run(metadata, index, cx);
                            }
                            this.load_run_page(run, None, cx);
                        }
                        this.history_load_state = TranscriptHistoryLoadState::Loaded;
                        if let Some(run) = this.pending_run_refresh.take() {
                            let page_is_loading = this
                                .loaded_runs
                                .iter()
                                .find(|loaded| loaded.metadata.run == run)
                                .is_some_and(|loaded| loaded.page_load_state.is_loading());
                            if !page_is_loading {
                                this.refresh_run_content(run, cx);
                            }
                        }
                    }
                    Err(error) => {
                        this.error = Some(transcript_error_copy(&error));
                        this.history_load_state = TranscriptHistoryLoadState::NotLoaded;
                    }
                }
                if std::mem::take(&mut this.history_reload_pending) {
                    this.load_history(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn apply_run_descriptors(
        &mut self,
        mut descriptors: Vec<SeatTranscriptRun>,
        cx: &mut Context<Self>,
    ) {
        let old_order = self.row_run_order();
        if let Some(run) = self.run
            && !descriptors.iter().any(|descriptor| descriptor.run == run)
            && let Some(active) = self
                .loaded_runs
                .iter()
                .find(|loaded| loaded.metadata.run == run)
        {
            let mut current_first = Vec::with_capacity(descriptors.len() + 1);
            current_first.push(active.metadata.clone());
            current_first.extend(descriptors);
            descriptors = current_first;
        }
        self.run_descriptors = descriptors;
        let updates: Vec<_> = self
            .loaded_runs
            .iter()
            .filter_map(|loaded| {
                self.run_descriptors
                    .iter()
                    .find(|descriptor| descriptor.run == loaded.metadata.run)
                    .map(|descriptor| merge_run_descriptor(&loaded.metadata, descriptor))
                    .filter(|descriptor| descriptor != &loaded.metadata)
            })
            .collect();
        for metadata in updates {
            if let Some(loaded) = self
                .loaded_runs
                .iter_mut()
                .find(|loaded| loaded.metadata.run == metadata.run)
            {
                loaded.metadata = metadata.clone();
            }
            self.replace_run_prompt_rows(metadata.run, cx);
        }
        for loaded in &mut self.loaded_runs {
            loaded.descriptor_index = self
                .run_descriptors
                .iter()
                .position(|descriptor| descriptor.run == loaded.metadata.run)
                .unwrap_or(usize::MAX);
        }
        self.loaded_runs
            .sort_by_key(|loaded| loaded.descriptor_index);
        if old_order != self.loaded_run_order() {
            self.reorder_run_rows();
        }
        if self.run.is_none() {
            self.run = self
                .run_descriptors
                .first()
                .map(|descriptor| descriptor.run);
        }
        self.recalculate_loaded_run_count();
    }

    fn recalculate_loaded_run_count(&mut self) {
        self.next_older_run_index = self
            .run_descriptors
            .iter()
            .take_while(|descriptor| {
                self.loaded_runs
                    .iter()
                    .any(|loaded| loaded.metadata.run == descriptor.run)
            })
            .count();
    }

    fn insert_loaded_run(
        &mut self,
        metadata: SeatTranscriptRun,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let run = metadata.run;
        if self
            .loaded_runs
            .iter()
            .any(|loaded| loaded.metadata.run == run)
        {
            return;
        }
        let descriptor_index = self
            .run_descriptors
            .iter()
            .position(|descriptor| descriptor.run == run)
            .unwrap_or(index);
        let index = self
            .loaded_runs
            .iter()
            .position(|loaded| loaded.descriptor_index > descriptor_index)
            .unwrap_or(self.loaded_runs.len());
        self.loaded_runs.insert(
            index,
            LoadedTranscriptRun {
                metadata,
                descriptor_index,
                next_cursor: None,
                page_load_state: TranscriptPageLoadState::NotLoaded,
            },
        );
        self.prepare_prompt_code_controls(run, cx);
        let insertion = self.row_insertion_for_run_index(index);
        let prompts = self.prompt_rows(run);
        let count = prompts.len();
        self.rows.splice(insertion..insertion, prompts);
        if count > 0 {
            self.list.splice(insertion..insertion, count);
        }
        self.recalculate_loaded_run_count();
        cx.notify();
    }

    fn reorder_run_rows(&mut self) {
        let mut rows = Vec::with_capacity(self.rows.len());
        for loaded in &self.loaded_runs {
            rows.extend(
                self.rows
                    .iter()
                    .filter(|row| row.run == loaded.metadata.run)
                    .cloned(),
            );
        }
        let old_count = self.rows.len();
        let new_count = rows.len();
        self.rows = rows;
        self.list.splice(0..old_count, new_count);
    }

    fn row_run_order(&self) -> Vec<RunId> {
        let mut order = Vec::new();
        for row in &self.rows {
            if order.last() != Some(&row.run) {
                order.push(row.run);
            }
        }
        order
    }

    fn loaded_run_order(&self) -> Vec<RunId> {
        self.loaded_runs
            .iter()
            .filter(|loaded| self.rows.iter().any(|row| row.run == loaded.metadata.run))
            .map(|loaded| loaded.metadata.run)
            .collect()
    }

    fn row_insertion_for_run_index(&self, index: usize) -> usize {
        self.loaded_runs
            .iter()
            .skip(index + 1)
            .find_map(|loaded| {
                self.rows
                    .iter()
                    .position(|row| row.run == loaded.metadata.run)
            })
            .unwrap_or(self.rows.len())
    }

    fn prompt_rows(&self, run: RunId) -> Vec<TranscriptRow> {
        let Some(loaded) = self
            .loaded_runs
            .iter()
            .find(|loaded| loaded.metadata.run == run)
        else {
            return Vec::new();
        };
        loaded
            .metadata
            .user_messages
            .iter()
            .enumerate()
            .map(|(index, message)| TranscriptRow {
                run,
                kind: TranscriptRowKind::Prompt {
                    task: loaded.metadata.task,
                    index,
                    message: message.clone(),
                },
            })
            .collect()
    }

    fn replace_run_prompt_rows(&mut self, run: RunId, cx: &mut Context<Self>) {
        self.prepare_prompt_code_controls(run, cx);
        let start = self
            .rows
            .iter()
            .position(|row| row.run == run)
            .unwrap_or_else(|| {
                self.loaded_runs
                    .iter()
                    .position(|loaded| loaded.metadata.run == run)
                    .map_or(self.rows.len(), |index| {
                        self.row_insertion_for_run_index(index)
                    })
            });
        let old_count = self.rows.iter().filter(|row| row.run == run).count();
        let old_blocks = self
            .rows
            .iter()
            .filter(|row| row.run == run && matches!(row.kind, TranscriptRowKind::Block(_)))
            .cloned()
            .collect::<Vec<_>>();
        let mut replacement = self.prompt_rows(run);
        replacement.extend(old_blocks);
        let new_count = replacement.len();
        self.rows.retain(|row| row.run != run);
        self.rows.splice(start..start, replacement);
        self.list.splice(start..start + old_count, new_count);
        cx.notify();
    }

    fn prepare_prompt_code_controls(&mut self, run: RunId, cx: &mut Context<Self>) {
        let Some(loaded) = self
            .loaded_runs
            .iter()
            .find(|loaded| loaded.metadata.run == run)
        else {
            return;
        };
        let task = loaded.metadata.task;
        let messages = loaded.metadata.user_messages.clone();
        for (index, message) in messages.iter().enumerate() {
            self.prepare_message_code_controls(
                TranscriptMessageKey::Prompt { run, task, index },
                message,
                cx,
            );
        }
    }

    fn remove_run(&mut self, run: RunId) {
        let start = self.rows.iter().position(|row| row.run == run);
        let old_count = self.rows.iter().filter(|row| row.run == run).count();
        if let Some(start) = start {
            self.rows.retain(|row| row.run != run);
            self.list.splice(start..start + old_count, 0);
        }
        self.loaded_runs.retain(|loaded| loaded.metadata.run != run);
        self.code_scroll_controls
            .retain(|target, _| target.run() != run);
        self.expanded_message_details.retain(|key| key.run() != run);
        self.expanded_tool_calls.retain(|(key, _)| key.run() != run);
        self.recalculate_loaded_run_count();
    }

    fn request_older_run(&mut self, cx: &mut Context<Self>) {
        if !self.history_lookup_allowed
            || self.history_load_state != TranscriptHistoryLoadState::Loaded
            || matches!(self.older_run_load_state, OlderRunLoadState::Loading(_))
            || self.next_older_run_index >= self.run_descriptors.len()
        {
            return;
        }
        if self
            .loaded_runs
            .iter()
            .any(|loaded| loaded.page_load_state.is_loading())
        {
            self.older_run_load_state = OlderRunLoadState::Pending;
            return;
        }
        let metadata = self.run_descriptors[self.next_older_run_index].clone();
        let run = metadata.run;
        self.insert_loaded_run(metadata, 0, cx);
        self.older_run_load_state = OlderRunLoadState::Loading(run);
        self.load_run_page(run, None, cx);
    }

    fn is_loading_older_run(&self, run: RunId) -> bool {
        self.older_run_load_state == OlderRunLoadState::Loading(run)
    }

    fn load_run_page(
        &mut self,
        run: RunId,
        cursor: Option<TranscriptCursor>,
        cx: &mut Context<Self>,
    ) {
        let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        else {
            return;
        };
        if loaded.page_load_state.is_loading()
            || (loaded.page_load_state.first_page_loaded() && cursor.is_none())
        {
            return;
        }
        let loading_next_page = cursor.is_some();
        loaded.page_load_state = loaded.page_load_state.begin_loading();
        let target = self.target;
        let request_generation = self.request_generation;
        let data = self.data.clone();
        self.error = None;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_transcript_content_page(run, cursor).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target || this.request_generation != request_generation {
                    return;
                }
                this.load_task = None;
                match result {
                    Ok(page) => {
                        if !this.accept_page(run, page, cx) {
                            this.error =
                                Some("This transcript page no longer matches the selected seat.");
                            if this.is_loading_older_run(run) {
                                this.remove_run(run);
                                this.older_run_load_state = OlderRunLoadState::Retry;
                            } else if let Some(loaded) = this
                                .loaded_runs
                                .iter_mut()
                                .find(|loaded| loaded.metadata.run == run)
                            {
                                loaded.page_load_state = if loading_next_page {
                                    TranscriptPageLoadState::Loaded
                                } else {
                                    TranscriptPageLoadState::NotLoaded
                                };
                            }
                        }
                        if this.is_loading_older_run(run) {
                            this.older_run_load_state = OlderRunLoadState::Idle;
                            this.recalculate_loaded_run_count();
                        }
                    }
                    Err(error) => {
                        if this.is_loading_older_run(run) {
                            this.remove_run(run);
                            this.older_run_load_state = OlderRunLoadState::Retry;
                        } else if let Some(loaded) = this
                            .loaded_runs
                            .iter_mut()
                            .find(|loaded| loaded.metadata.run == run)
                        {
                            loaded.page_load_state = if loading_next_page {
                                TranscriptPageLoadState::Loaded
                            } else {
                                TranscriptPageLoadState::NotLoaded
                            };
                        }
                        this.error = Some(transcript_error_copy(&error));
                    }
                }
                if this.older_run_load_state == OlderRunLoadState::Pending {
                    this.older_run_load_state = OlderRunLoadState::Idle;
                    this.request_older_run(cx);
                }
                if this.pending_run_refresh.is_some()
                    && !this
                        .loaded_runs
                        .iter()
                        .any(|loaded| loaded.page_load_state.is_loading())
                {
                    this.load_history(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn refresh_from_durable_event(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.run {
            self.pending_run_refresh = Some(run);
        }
        if !self
            .loaded_runs
            .iter()
            .any(|loaded| loaded.page_load_state.is_loading())
        {
            self.load_history(cx);
        } else if self.history_load_state == TranscriptHistoryLoadState::Loading {
            self.history_reload_pending = true;
        }
        cx.notify();
    }

    fn refresh_run_content(&mut self, run: RunId, cx: &mut Context<Self>) {
        if self
            .loaded_runs
            .iter()
            .any(|loaded| loaded.page_load_state.is_loading())
        {
            self.pending_run_refresh = Some(run);
            return;
        }
        let mut start = None;
        let mut end = None;
        for (index, row) in self.rows.iter().enumerate() {
            if row.run == run && matches!(row.kind, TranscriptRowKind::Block(_)) {
                start.get_or_insert(index);
                end = Some(index + 1);
            }
        }
        if let (Some(start), Some(end)) = (start, end) {
            self.rows.drain(start..end);
            self.list.splice(start..end, 0);
        }
        self.code_scroll_controls
            .retain(|target, _| target.run() != run);
        self.expanded_message_details.retain(|key| key.run() != run);
        self.expanded_tool_calls.retain(|(key, _)| key.run() != run);
        if let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        {
            loaded.next_cursor = None;
            loaded.page_load_state = TranscriptPageLoadState::NotLoaded;
        } else if let Some(metadata) = self
            .run_descriptors
            .iter()
            .find(|item| item.run == run)
            .cloned()
        {
            self.insert_loaded_run(metadata, self.loaded_runs.len(), cx);
        }
        self.error = None;
        self.load_run_page(run, None, cx);
    }

    fn load_next_page(&mut self, cx: &mut Context<Self>) {
        let Some(loaded) = self.pageable_run() else {
            self.load_history(cx);
            return;
        };
        let run = loaded.metadata.run;
        let cursor = loaded.next_cursor;
        if cursor.is_some() {
            self.load_run_page(run, cursor, cx);
        }
    }

    fn retry_load(&mut self, cx: &mut Context<Self>) {
        if self.older_run_load_state == OlderRunLoadState::Retry {
            self.older_run_load_state = OlderRunLoadState::Idle;
            self.request_older_run(cx);
        } else if self.history_load_state != TranscriptHistoryLoadState::Loaded {
            self.load_history(cx);
        } else {
            self.load_next_page(cx);
        }
    }

    fn accept_page(
        &mut self,
        requested_run: RunId,
        page: TranscriptContentPage,
        cx: &mut Context<Self>,
    ) -> bool {
        if page.project != self.target.project
            || page.run != requested_run
            || !self
                .loaded_runs
                .iter()
                .any(|loaded| loaded.metadata.run == page.run)
        {
            return false;
        }
        let run = page.run;
        let next_cursor = page.next_cursor;
        let blocks = transcript_blocks_without_repeated_hook_configuration_diagnostics(
            run,
            &self.rows,
            page.blocks,
        );
        let count = blocks.len();
        self.prepare_code_scroll_controls(run, &blocks, cx);
        let rows = blocks
            .into_iter()
            .map(|block| TranscriptRow {
                run,
                kind: TranscriptRowKind::Block(block),
            })
            .collect::<Vec<_>>();
        let start = self.row_end_for_run(run);
        self.rows.splice(start..start, rows);
        if count > 0 {
            self.list.splice(start..start, count);
        }
        if let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        {
            loaded.next_cursor = next_cursor;
            loaded.page_load_state = TranscriptPageLoadState::Loaded;
        }
        true
    }

    fn row_end_for_run(&self, run: RunId) -> usize {
        self.rows
            .iter()
            .rposition(|row| row.run == run)
            .map_or_else(
                || {
                    self.loaded_runs
                        .iter()
                        .position(|loaded| loaded.metadata.run == run)
                        .map_or(self.rows.len(), |index| {
                            self.row_insertion_for_run_index(index)
                        })
                },
                |index| index + 1,
            )
    }

    fn pageable_run(&self) -> Option<&LoadedTranscriptRun> {
        self.loaded_runs
            .iter()
            .find(|loaded| loaded.page_load_state.is_loading())
            .or_else(|| {
                self.run.and_then(|run| {
                    self.loaded_runs
                        .iter()
                        .find(|loaded| loaded.metadata.run == run && loaded.next_cursor.is_some())
                })
            })
            .or_else(|| {
                self.loaded_runs
                    .iter()
                    .find(|loaded| loaded.next_cursor.is_some())
            })
    }

    fn current_page_state(&self) -> TranscriptPageLoadState {
        self.pageable_run()
            .map_or(TranscriptPageLoadState::NotLoaded, |loaded| {
                loaded.page_load_state
            })
    }

    fn current_cursor(&self) -> Option<TranscriptCursor> {
        self.pageable_run().and_then(|loaded| loaded.next_cursor)
    }

    fn follow_latest(&mut self, cx: &mut Context<Self>) {
        self.list.scroll_to_end();
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    fn page_label(&self) -> Option<String> {
        if self.run_waiting() || self.tool_activity_active() {
            return None;
        }
        if matches!(self.older_run_load_state, OlderRunLoadState::Loading(_)) {
            return Some("Loading older transcript".to_owned());
        }
        if self.current_page_state().is_loading() && self.rows.is_empty() {
            return Some("Loading transcript".to_owned());
        }
        if self.rows.is_empty() {
            return None;
        }
        transcript_truncation_notice(self.current_cursor().is_some()).map(str::to_owned)
    }

    fn run_waiting(&self) -> bool {
        let state = if self.run.is_none() {
            ActiveRunWaitingState::NoRun
        } else if self.tool_activity_active() {
            ActiveRunWaitingState::UsingTool
        } else if !self.active_run_waiting {
            ActiveRunWaitingState::NotWaiting
        } else if self.provisional_text.is_empty() {
            ActiveRunWaitingState::WaitingForOutput
        } else {
            ActiveRunWaitingState::HasOutput
        };
        should_show_active_run_waiting(state)
    }

    fn tool_activity_active(&self) -> bool {
        self.run.is_some_and(|run| {
            self.tool_activity.as_ref().is_some_and(|activity| {
                activity.run == run
                    && activity.phase == hull_runtime::ToolActivityPhase::Active
                    && activity.active_call_count > 0
            })
        })
    }

    fn show_copied(&mut self, target: TranscriptCopyTarget, cx: &mut Context<Self>) {
        self.copy_generation = self.copy_generation.wrapping_add(1);
        let generation = self.copy_generation;
        self.copied_target = Some(target);
        let _ = self.copy_task.replace(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.copy_generation == generation {
                    this.copied_target = None;
                    cx.notify();
                }
            });
        }));
    }
}

fn current_run(seat: &RuntimeSeatView) -> Option<RunId> {
    match &seat.current_run {
        ViewAvailability::Available(Some(run)) => Some(*run),
        ViewAvailability::Available(None)
        | ViewAvailability::Unavailable
        | ViewAvailability::Unsupported
        | ViewAvailability::Unknown => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ActiveRunWaitingState {
    NoRun,
    NotWaiting,
    HasOutput,
    UsingTool,
    WaitingForOutput,
}

fn should_show_active_run_waiting(state: ActiveRunWaitingState) -> bool {
    state == ActiveRunWaitingState::WaitingForOutput
}

enum ProvisionalStreamTransition {
    Ignore,
    Append {
        reset_text: bool,
        reset_sequence: bool,
    },
}

fn provisional_stream_transition(
    event_run_matches: bool,
    active_attempt: Option<AttemptId>,
    displayed_attempt: Option<AttemptId>,
    last_sequence: u64,
    event_attempt: AttemptId,
    event_sequence: u64,
) -> ProvisionalStreamTransition {
    if !event_run_matches || active_attempt.is_some_and(|active| active != event_attempt) {
        return ProvisionalStreamTransition::Ignore;
    }

    let attempt_changed = displayed_attempt != Some(event_attempt);
    let provider_call_restarted = !attempt_changed && event_sequence <= last_sequence;
    ProvisionalStreamTransition::Append {
        reset_text: attempt_changed,
        reset_sequence: attempt_changed || provider_call_restarted,
    }
}

#[derive(Clone, Copy)]
struct ProvisionalOutputEvent<'a> {
    run_matches: bool,
    active_attempt: Option<AttemptId>,
    attempt: AttemptId,
    sequence: u64,
    delta: &'a str,
}

fn append_provisional_output(
    text: &mut String,
    displayed_attempt: &mut Option<AttemptId>,
    last_sequence: &mut u64,
    event: ProvisionalOutputEvent<'_>,
) -> bool {
    let ProvisionalStreamTransition::Append {
        reset_text,
        reset_sequence,
    } = provisional_stream_transition(
        event.run_matches,
        event.active_attempt,
        *displayed_attempt,
        *last_sequence,
        event.attempt,
        event.sequence,
    )
    else {
        return false;
    };

    if reset_text {
        text.clear();
    }
    if reset_sequence {
        *last_sequence = 0;
    }
    *displayed_attempt = Some(event.attempt);
    if event.sequence <= *last_sequence {
        return false;
    }
    *last_sequence = event.sequence;
    text.push_str(event.delta);
    true
}

fn apply_activity_attempt_change(
    text: &mut String,
    displayed_attempt: &mut Option<AttemptId>,
    last_sequence: &mut u64,
    active_attempt: AttemptId,
) {
    if *displayed_attempt != Some(active_attempt) {
        text.clear();
    }
    *displayed_attempt = Some(active_attempt);
    *last_sequence = 0;
}

fn selection_matches(
    project: hull_core::ProjectId,
    target: SeatViewTarget,
    seat: &RuntimeSeatView,
) -> bool {
    project == target.project && seat.project == target.project && seat.seat == target.seat
}

fn transcript_error_copy(error: &ProjectLoadError) -> &'static str {
    match error {
        ProjectLoadError::Busy => "Transcript is busy. Try again in a moment.",
        ProjectLoadError::Runtime(_)
        | ProjectLoadError::TaskFailed(_)
        | ProjectLoadError::ExecutorStopped => "Transcript could not be loaded. Try again.",
    }
}

#[cfg(test)]
pub(crate) mod tests;
