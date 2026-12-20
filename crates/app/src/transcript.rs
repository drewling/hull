//! Bounded, virtualized transcript for one selected seat run.
mod activity;
mod disclosures;
mod find;
mod history;
pub(crate) mod images;
pub(crate) mod links;
mod navigator;
mod presentation;
use crate::format::{is_control_or_bidi, without_control_and_bidi};
mod questions;
mod rewind;
mod scroll_motion;
mod toolbar;

use gpui::{
    Context, EventEmitter, FocusHandle, FollowMode, InteractiveElement, ListAlignment, ListState,
    Render, ScrollHandle, StatefulInteractiveElement, Task, Window, div, list, point, prelude::*,
    px,
};
use gpui_component::{Selectable, button::Button};
use hull_core::{
    AttemptId, ContentBlock, Message, Role, RunId, SeatView as RuntimeSeatView, TaskId, ToolCallId,
    ToolResult, TranscriptCursor, TranscriptMessageBlock, TranscriptPage, ViewError,
};
use hull_runtime::{ContextUsageSnapshot, ContextUsageState, RuntimeError, SeatTranscriptRun};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

use self::disclosures::Disclosures;
pub(crate) use self::navigator::navigator_bindings;
pub(crate) use self::presentation::code_scroll_bindings;
use crate::components::CHAT_COLUMN_MAX_WIDTH;
use crate::{
    runtime_data::{
        ProjectLoadError, RunProvisionalEvent, RunProvisionalReceiver, RuntimeHostData, StartedRun,
        TranscriptFragmentAssembly,
    },
    seat_view::SeatViewTarget,
};

const LIST_OVERDRAW: f32 = 180.0;
/// How often a running shell call's elapsed time and latest output refresh.
const LIVE_SHELL_TICK: Duration = Duration::from_secs(1);
/// `spring_control` settles a disclosure within this window.
const DISCLOSURE_SETTLE: Duration = Duration::from_millis(300);

/// The centred chat column every transcript renders into.
pub(crate) fn chat_column() -> gpui::Div {
    div().w(px(CHAT_COLUMN_MAX_WIDTH)).max_w_full().min_w_0()
}

pub(crate) struct TranscriptView {
    window: gpui::AnyWindowHandle,
    question_answers:
        HashMap<hull_core::DecisionId, gpui::Entity<crate::decisions_view::DecisionsView>>,
    data: RuntimeHostData,
    target: SeatViewTarget,
    seat_name: String,
    run: Option<RunId>,
    history_lookup_allowed: bool,
    run_descriptors: Vec<SeatTranscriptRun>,
    pub(crate) live_failure: Option<RunId>,
    loaded_runs: Vec<LoadedTranscriptRun>,
    /// Shared with the list renderer so a frame borrows rows instead of copying them; change it
    /// only through `edit_rows`, which keeps `tool_pairs` in step.
    rows: Rc<Vec<TranscriptRow>>,
    tool_pairs: Rc<TranscriptToolPairs>,
    navigation_turns: Vec<navigator::Turn>,
    tool_groups: Rc<presentation::ToolGroups>,
    next_older_run_index: usize,
    history_load_state: TranscriptHistoryLoadState,
    // Reloads reuse history_load_state, but must not withdraw an already available composer.
    initial_history: InitialHistory,
    older_run_load_state: OlderRunLoadState,
    /// Runs with saved messages this view has not read yet, oldest change first.
    pending_run_refreshes: Vec<RunId>,
    /// A durable update arrived while the reader followed the tail, which may need more pages.
    follow_tail_run: Option<RunId>,
    /// Drop the live reply once the refresh that carries its saved copy lands.
    provisional_drop_requested: Option<u64>,
    provisional_drop_armed: Option<u64>,
    history_reload_pending: bool,
    list: ListState,
    toolbar_focus: FocusHandle,
    reading_focus: FocusHandle,
    follow_latest_focus: FocusHandle,
    scroll_motion: scroll_motion::ScrollMotion,
    navigator: navigator::NavigatorState,
    /// One task per load, the run list under `None` and each run's page under its id, so starting
    /// one load never drops another and leaves it marked as loading.
    load_tasks: HashMap<Option<RunId>, Task<()>>,
    /// When the chat last loaded rows or was scrolled, and the wait that releases idle rows.
    last_used: std::time::Instant,
    idle_release: Option<Task<()>>,
    error: Option<&'static str>,
    error_owner: std::sync::Arc<()>,
    dismissed_error: Option<std::sync::Arc<()>>,
    active: bool,
    failed_page: Option<(RunId, Option<TranscriptCursor>)>,
    copied: crate::copy_feedback::CopyFeedback<TranscriptCopyTarget>,
    code_scroll_controls: Rc<HashMap<TranscriptCopyTarget, TranscriptCodeScrollControl>>,
    expanded_message_details: HashSet<TranscriptMessageKey>,
    message_images: images::MessageImages,
    /// Parsed Markdown image keys in loaded rows, rebuilt only when those rows change.
    shown_message_images: HashSet<gpui::SharedString>,
    /// Image keys observed by the streaming Markdown renderer.
    live_image_keys: HashSet<gpui::SharedString>,
    /// Rows and live images the thumbnails were last matched against.
    images_synced: Option<(u64, HashSet<gpui::SharedString>)>,
    /// Owns parsed live-image work for this reply and working-directory context.
    live_image_owner: std::sync::Arc<()>,
    /// Counts row edits, so work keyed to the rows can tell they changed.
    rows_version: u64,
    /// Relayed seat messages use a separate disclosure from tool-result details.
    expanded_relayed_messages: Disclosures<TranscriptMessageKey>,
    expanded_tool_calls: Disclosures<(TranscriptMessageKey, ToolCallId)>,
    /// Tool-call groups, by the row that starts the group.
    expanded_tool_groups: Disclosures<TranscriptMessageKey>,
    /// What the active run's running shell calls have printed so far.
    live_shell: Rc<HashMap<ToolCallId, hull_runtime::LiveShellOutput>>,
    provisional_text: String,
    /// The reasoning summary of the response still streaming, shown as a Thinking row.
    provisional_reasoning: String,
    /// The live Thinking row; saved rows open by message.
    live_thinking: Disclosures<()>,
    expanded_thinking: Disclosures<TranscriptMessageKey>,
    context_usage: ContextUsage,
    provisional_attempt: Option<AttemptId>,
    provisional_sequence: u64,
    stream_task: Option<Task<()>>,
    active_run_waiting: bool,
    tool_activity: Option<hull_runtime::ToolActivitySnapshot>,
    tool_activity_task: Option<Task<()>>,
    find: Option<find::FindState>,
    /// The handoff prompt to scroll to once its page loads.
    pending_reveal: Option<TaskId>,
    rewind: Option<rewind::PendingRewind>,
    rewind_focus: FocusHandle,
}

impl TranscriptView {
    /// Only the latest toggle can finish a transition after a rapid reversal.
    fn settle_disclosure(
        &mut self,
        settle: impl FnOnce(&mut Self) -> bool + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DISCLOSURE_SETTLE).await;
            this.update(cx, |this, cx| {
                if settle(this) {
                    // A close removes retained state. An open keeps it so virtualized rows remount settled.
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

pub(crate) fn context_used_tokens(snapshot: hull_runtime::ContextUsageSnapshot) -> Option<u64> {
    snapshot
        .tokens
        .cache_read
        .zip(snapshot.tokens.cache_write)
        .and_then(|(read, write)| snapshot.tokens.input.checked_add(read)?.checked_add(write))
}

fn complete_context_usage(snapshot: ContextUsageSnapshot) -> bool {
    context_used_tokens(snapshot).is_some()
        && snapshot
            .context_window_tokens
            .is_some_and(|window| window > 0)
}

/// What the context meter shows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ContextUsage {
    /// Nothing has been reported for this seat since Hull started.
    #[default]
    Unknown,
    /// The reading of the latest response.
    Latest(ContextUsageSnapshot),
    /// An earlier reading, kept while the current one is unknown or incomplete.
    Previous(ContextUsageSnapshot),
}

impl ContextUsage {
    fn snapshot(self) -> Option<ContextUsageSnapshot> {
        match self {
            Self::Unknown => None,
            Self::Latest(snapshot) | Self::Previous(snapshot) => Some(snapshot),
        }
    }

    /// The same reading, labelled as previous.
    fn previous(self) -> Self {
        self.snapshot().map_or(Self::Unknown, Self::Previous)
    }

    /// The seat's last reading in Runtime: latest for `run`, otherwise previous.
    fn of_seat(data: &RuntimeHostData, seat: hull_core::SeatId, run: Option<RunId>) -> Self {
        match data.runtime.context_usage(seat) {
            Some((reported, ContextUsageState::Reported(snapshot))) if Some(reported) == run => {
                Self::Latest(snapshot)
            }
            Some((_, ContextUsageState::Reported(snapshot))) => Self::Previous(snapshot),
            Some((_, ContextUsageState::Unknown)) | None => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum TranscriptEvent {
    OpenFileRequested {
        target: SeatViewTarget,
        path: std::path::PathBuf,
        lines: Option<links::CitedLines>,
    },
    ContextUsageChanged {
        target: SeatViewTarget,
        usage: ContextUsage,
    },
    /// A handoff row's recipient, opened at the prompt that handoff created.
    OpenSeatRequested {
        project: Option<hull_core::ProjectId>,
        seat: hull_core::SeatId,
        task: Option<TaskId>,
    },
    /// The chat was rewound; a rewound user message goes back to the composer.
    Rewound {
        target: SeatViewTarget,
        restored: Option<crate::runtime_data::TakenBackMessage>,
    },
}

impl EventEmitter<TranscriptEvent> for TranscriptView {}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum TranscriptPageLoadState {
    #[default]
    NotLoaded,
    LoadingFirstPage,
    Loaded,
    LoadingNextPage,
    FailedNextPage,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum TranscriptHistoryLoadState {
    #[default]
    NotLoaded,
    Loading,
    Loaded,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum InitialHistory {
    #[default]
    Pending,
    Failed,
    Loaded,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum OlderRunLoadState {
    #[default]
    Idle,
    Loading(RunId),
    Pending,
    Retry {
        run: RunId,
        error: &'static str,
    },
}

#[derive(Clone)]
struct LoadedTranscriptRun {
    metadata: SeatTranscriptRun,
    descriptor_index: usize,
    /// Cursor past the last page ever loaded; it loads when the chat is read at its end.
    next_cursor: Option<TranscriptCursor>,
    fragment_cursor: Option<TranscriptCursor>,
    fragment_assembly: Option<TranscriptFragmentAssembly>,
    page_load_state: TranscriptPageLoadState,
    /// The cursor each loaded page started after, so a page dropped from memory can load again.
    pages: Vec<Option<TranscriptCursor>>,
    /// The pages whose rows are in memory: always one run of neighbours.
    resident: std::ops::Range<usize>,
}

impl LoadedTranscriptRun {
    fn new(metadata: SeatTranscriptRun, descriptor_index: usize) -> Self {
        Self {
            metadata,
            descriptor_index,
            next_cursor: None,
            fragment_cursor: None,
            fragment_assembly: None,
            page_load_state: TranscriptPageLoadState::NotLoaded,
            pages: Vec::new(),
            resident: 0..0,
        }
    }

    /// The cursor that continues the message being assembled, else loads the page after the ones
    /// in memory.
    fn next_page(&self) -> Option<TranscriptCursor> {
        self.fragment_cursor.or_else(|| {
            self.pages
                .get(self.resident.end)
                .copied()
                .unwrap_or(self.next_cursor)
        })
    }

    /// The cursor the last page in memory started after; None for a run with nothing in memory.
    fn last_page_start(&self) -> Option<Option<TranscriptCursor>> {
        self.pages.get(self.resident.end.checked_sub(1)?).copied()
    }

    /// Whether a page starting after `after` is the last page in memory, loaded again.
    fn reloads_last_page(&self, after: Option<u64>) -> bool {
        self.last_page_start()
            .is_some_and(|start| start.and_then(TranscriptCursor::after_sequence) == after)
    }

    /// Whether a page starting after `after` is the page just before the ones in memory. Pages
    /// match by where they start, since a cursor's high-water mark moves as the run grows.
    fn is_earlier_page(&self, after: Option<u64>) -> bool {
        self.resident
            .start
            .checked_sub(1)
            .and_then(|page| self.pages.get(page))
            .is_some_and(|start| start.and_then(TranscriptCursor::after_sequence) == after)
    }

    /// A page before the ones in memory; its cursor is None for the run's first page. None while
    /// a message is being assembled, which must finish first.
    fn earlier_page(&self) -> Option<Option<TranscriptCursor>> {
        if self.fragment_cursor.is_some() {
            return None;
        }
        let page = self.resident.start.checked_sub(1)?;
        self.pages.get(page).copied()
    }

    /// The run has saved pages that are not in memory.
    fn has_unloaded_pages(&self) -> bool {
        self.earlier_page().is_some() || self.next_page().is_some()
    }
}

#[derive(Clone, PartialEq)]
struct TranscriptRow {
    run: RunId,
    kind: TranscriptRowKind,
}

#[derive(Clone, PartialEq)]
enum TranscriptRowKind {
    Prompt {
        task: TaskId,
        index: usize,
        message: Message,
        /// When the run began, the saved time of its task input.
        started_at: hull_core::Timestamp,
        /// Who asked for the fresh start this run began with, and why.
        fresh_start: Option<String>,
    },
    Block(TranscriptMessageBlock),
    TerminalNotice,
}

impl TranscriptRow {
    fn key(&self) -> TranscriptMessageKey {
        match &self.kind {
            TranscriptRowKind::Prompt { task, index, .. } => TranscriptMessageKey::Prompt {
                run: self.run,
                task: *task,
                index: *index,
            },
            TranscriptRowKind::Block(block) => TranscriptMessageKey::Block {
                run: self.run,
                sequence: block.sequence,
            },
            TranscriptRowKind::TerminalNotice => {
                TranscriptMessageKey::TerminalNotice { run: self.run }
            }
        }
    }

    fn message(&self) -> Option<&Message> {
        match &self.kind {
            TranscriptRowKind::Prompt { message, .. } => Some(message),
            TranscriptRowKind::Block(block) => Some(&block.message),
            TranscriptRowKind::TerminalNotice => None,
        }
    }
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

/// Where each call's result is, so the pairing points into the rows instead of copying outputs.
#[derive(Default)]
struct TranscriptToolPairs {
    results: HashMap<(RunId, ToolCallId), Pairing>,
}

enum Pairing {
    /// The result block at this row and block index.
    Result { row: usize, block: usize },
    /// A call that was cut short, given a cancelled result.
    Cancelled(ToolResult),
}

impl TranscriptToolPairs {
    fn result<'a>(
        &'a self,
        rows: &'a [TranscriptRow],
        run: RunId,
        call: ToolCallId,
    ) -> Option<&'a ToolResult> {
        match self.results.get(&(run, call))? {
            Pairing::Result { row, block } => {
                match rows.get(*row)?.message()?.content().get(*block)? {
                    ContentBlock::ToolResult(result) => Some(result),
                    _ => None,
                }
            }
            Pairing::Cancelled(result) => Some(result),
        }
    }

    /// Whether the call has a result row that the call card replaces.
    fn is_paired(&self, run: RunId, call: ToolCallId) -> bool {
        matches!(self.results.get(&(run, call)), Some(Pairing::Result { .. }))
    }
}

fn give_up(pairs: &mut TranscriptToolPairs, key: (RunId, ToolCallId)) {
    pairs.results.insert(
        key,
        Pairing::Cancelled(ToolResult::new(key.1, hull_core::ToolOutcome::Cancelled)),
    );
}

/// Pairs each tool call with its result. A call that has no result and cannot still be running
/// gets a cancelled one: the saved call list comes before dispatch, so a run cut short leaves
/// calls that never ran. Dispatch is in order and the next response follows the last result, so a
/// call is over once its run ended, a later call has a result, or a later response was saved.
fn transcript_tool_pairs(rows: &[TranscriptRow], ended: &HashSet<RunId>) -> TranscriptToolPairs {
    let mut calls = HashSet::new();
    let mut waiting: Vec<(RunId, ToolCallId)> = Vec::new();
    let mut pairs = TranscriptToolPairs::default();
    for (row_index, row) in rows.iter().enumerate() {
        let Some(message) = row.message() else {
            continue;
        };
        if message.role() == Role::Assistant {
            for key in std::mem::take(&mut waiting) {
                if key.0 == row.run {
                    give_up(&mut pairs, key);
                } else {
                    waiting.push(key);
                }
            }
        }
        for (block_index, block) in message.content().iter().enumerate() {
            match block {
                ContentBlock::ToolCall(call) => {
                    calls.insert((row.run, call.id()));
                    waiting.push((row.run, call.id()));
                }
                ContentBlock::ToolResult(result)
                    if calls.contains(&(row.run, result.call_id())) =>
                {
                    let key = (row.run, result.call_id());
                    pairs.results.insert(
                        key,
                        Pairing::Result {
                            row: row_index,
                            block: block_index,
                        },
                    );
                    if let Some(position) = waiting.iter().position(|waiting| *waiting == key) {
                        // Calls before this one in the batch were passed over.
                        waiting.remove(position);
                        let mut index = 0;
                        waiting.retain(|other| {
                            index += 1;
                            let passed = index <= position && other.0 == row.run;
                            if passed {
                                give_up(&mut pairs, *other);
                            }
                            !passed
                        });
                    }
                }
                ContentBlock::Text { .. }
                | ContentBlock::Image { .. }
                | ContentBlock::File { .. }
                | ContentBlock::ToolResult(_) => {}
            }
        }
    }
    for key in waiting.into_iter().filter(|key| ended.contains(&key.0)) {
        give_up(&mut pairs, key);
    }
    pairs
}

fn transcript_message_without_paired_results<'a>(
    message: &'a Message,
    run: RunId,
    pairs: &TranscriptToolPairs,
) -> Option<Cow<'a, Message>> {
    let paired = |block: &ContentBlock| matches!(block, ContentBlock::ToolResult(result) if pairs.is_paired(run, result.call_id()));
    if message.content().iter().any(paired) && presentation::failed_hook_summary(message).is_some()
    {
        return Some(Cow::Borrowed(message));
    }
    if !message.content().iter().any(paired) {
        return Some(Cow::Borrowed(message));
    }
    let mut content = Vec::new();
    for block in message.content() {
        if paired(block) {
            // The tool group already shows the text. Keep saved images on their original row.
            block.visit_images(&mut |artifact| {
                content.push(ContentBlock::Image {
                    artifact: artifact.clone(),
                })
            });
        } else {
            content.push(block.clone());
        }
    }
    if content.is_empty() {
        return None;
    }
    let mut visible = Message::new(message.id(), message.role(), content);
    if let Some(summary) = message.reasoning_summary() {
        visible = visible.with_reasoning_summary(summary);
    }
    if let Some(label) = message.sender_label() {
        visible = visible.with_sender_label(label.to_owned());
    }
    if let Some(display) = message.display_text() {
        visible = visible.with_display_text(display.to_owned());
    }
    Some(Cow::Owned(match message.covered_up_to() {
        Some(message_id) => visible.with_covered_up_to(message_id),
        None => visible,
    }))
}

fn transcript_message_for_display(message: &Message) -> Option<Cow<'_, Message>> {
    if message.covered_up_to().is_some() {
        return Some(Cow::Borrowed(message));
    }
    if hull_runtime::is_default_seat_system_message(message) {
        return None;
    }
    if message.role() == Role::HookNote
        && let [ContentBlock::Text { text }] = message.content()
        && let Some((event, detail)) = text.split_once(": ")
        && matches!(
            event,
            "SessionStart"
                | "UserPromptSubmit"
                | "PreToolUse"
                | "PostToolUse"
                | "PreCompact"
                | "Stop"
        )
        && (detail == "completed"
            || (detail.starts_with("started (") && detail.ends_with(')'))
            || (event == "UserPromptSubmit" && detail == "accepted")
            || (event == "SessionStart"
                && detail
                    .strip_prefix("completed (")
                    .and_then(|count| count.strip_suffix(" handler(s))"))
                    .is_some_and(|count| count.parse::<usize>().is_ok())))
    {
        return None;
    }
    Some(Cow::Borrowed(message))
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
    TerminalNotice {
        run: RunId,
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
            Self::Prompt { run, .. } | Self::Block { run, .. } | Self::TerminalNotice { run } => {
                run
            }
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
    fn message(self) -> TranscriptMessageKey {
        match self {
            Self::Message(message) | Self::Code { message, .. } => message,
        }
    }
}

type SyntaxHighlights = (
    std::sync::Arc<gpui_component::highlighter::HighlightTheme>,
    Vec<(std::ops::Range<usize>, gpui::HighlightStyle)>,
);

#[derive(Clone)]
struct TranscriptCodeScrollControl {
    scroll: ScrollHandle,
    focus: FocusHandle,
    copy_focus: FocusHandle,
    copy_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    block: gpui_kit::base::text::CodeBlock,
    line_numbers: gpui::SharedString,
    large: bool,
    /// Syntax highlights of `block` for the highlight theme they were computed with.
    syntax: std::cell::RefCell<Option<SyntaxHighlights>>,
}

impl TranscriptPageLoadState {
    fn is_loading(self) -> bool {
        matches!(self, Self::LoadingFirstPage | Self::LoadingNextPage)
    }

    fn first_page_loaded(self) -> bool {
        matches!(
            self,
            Self::Loaded | Self::LoadingNextPage | Self::FailedNextPage
        )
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
    /// Only the Hull chat composer has the gradient outline and glow.
    pub(crate) fn composer_glow(&self) -> crate::composer_pill::ComposerGlow {
        use crate::composer_pill::ComposerGlow;
        if self.target.project.is_some() {
            ComposerGlow::Plain
        } else {
            ComposerGlow::Hull
        }
    }

    /// False only while a seat's first history load is still in flight.
    pub(crate) fn is_history_settled(&self) -> bool {
        !self.history_lookup_allowed || self.initial_history != InitialHistory::Pending
    }

    /// The reader scrolled away from the latest message.
    pub(crate) fn is_reading_history(&self) -> bool {
        !self.rows.is_empty() && !self.list.is_following_tail()
    }

    pub(crate) fn is_find_open(&self) -> bool {
        self.find.is_some()
    }

    pub(crate) fn is_initial_hull_history_pending(&self) -> bool {
        self.target.project.is_none() && !self.is_history_settled()
    }

    pub(crate) fn is_hull_history_unresolved(&self) -> bool {
        self.target.project.is_none()
            && self.history_lookup_allowed
            && self.initial_history != InitialHistory::Loaded
    }

    pub(crate) fn is_empty_hull_chat(&self) -> bool {
        self.target.project.is_none()
            && self.run.is_none()
            && self.rows.is_empty()
            && self.error.is_none()
            && self.initial_history == InitialHistory::Loaded
    }

    pub(crate) fn new(
        data: RuntimeHostData,
        target: SeatViewTarget,
        seat_name: String,
        seat: Option<&RuntimeSeatView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let selection_matches = selection_matches(target, seat, data.hull_seat_id());
        let run = seat.filter(|_| selection_matches).and_then(current_run);
        let context_usage = ContextUsage::of_seat(&data, target.seat, run);
        let mut view = Self {
            window: window.window_handle(),
            question_answers: HashMap::new(),
            data,
            target,
            seat_name,
            run,
            history_lookup_allowed: selection_matches,
            run_descriptors: Vec::new(),
            live_failure: None,
            loaded_runs: Vec::new(),
            rows: Rc::default(),
            tool_pairs: Rc::default(),
            navigation_turns: Vec::new(),
            tool_groups: Rc::default(),
            next_older_run_index: 0,
            history_load_state: TranscriptHistoryLoadState::NotLoaded,
            initial_history: InitialHistory::Pending,
            older_run_load_state: OlderRunLoadState::Idle,
            pending_run_refreshes: Vec::new(),
            follow_tail_run: None,
            provisional_drop_requested: None,
            provisional_drop_armed: None,
            history_reload_pending: false,
            list: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW)),
            toolbar_focus: cx.focus_handle(),
            reading_focus: cx.focus_handle(),
            follow_latest_focus: cx.focus_handle(),
            scroll_motion: scroll_motion::ScrollMotion::default(),
            navigator: navigator::NavigatorState::new(cx),
            load_tasks: HashMap::new(),
            last_used: cx.background_executor().now(),
            idle_release: None,
            error: (!selection_matches)
                .then_some("Selected seat data does not match this transcript."),
            error_owner: std::sync::Arc::new(()),
            dismissed_error: None,
            active: true,
            failed_page: None,
            copied: Default::default(),
            code_scroll_controls: Rc::default(),
            expanded_message_details: HashSet::new(),
            message_images: images::MessageImages::default(),
            shown_message_images: HashSet::new(),
            live_image_keys: HashSet::new(),
            images_synced: None,
            live_image_owner: std::sync::Arc::new(()),
            rows_version: 0,
            expanded_relayed_messages: Disclosures::default(),
            expanded_tool_calls: Disclosures::default(),
            expanded_tool_groups: Disclosures::default(),
            live_shell: Rc::default(),
            provisional_text: String::new(),
            provisional_reasoning: String::new(),
            live_thinking: Disclosures::default(),
            expanded_thinking: Disclosures::default(),
            context_usage,
            provisional_attempt: None,
            provisional_sequence: 0,
            stream_task: None,
            active_run_waiting: false,
            tool_activity: None,
            tool_activity_task: None,
            find: None,
            pending_reveal: None,
            rewind: None,
            rewind_focus: cx.focus_handle(),
        };
        view.list.set_follow_mode(FollowMode::Tail);
        let weak = cx.entity().downgrade();
        let scroll_motion = view.scroll_motion.clone();
        view.list.set_scroll_handler(move |_, _, cx| {
            scroll_motion.cancel();
            // The callback holds the list borrow and reports the pre-scroll visible range.
            // Read the updated top after it returns before loading older history.
            let weak = weak.clone();
            cx.defer(move |cx| {
                // The view or window may already be closed.
                weak.update(cx, |view, cx| {
                    if view.list.logical_scroll_top().item_ix == 0 {
                        view.request_older_run(cx);
                    }
                    view.load_more_at_end(cx);
                    if view.error.is_none() {
                        view.settle_working_set(None, cx);
                    }
                    let viewport = view.navigator_viewport();
                    if viewport != view.navigator.viewport {
                        view.navigator.viewport = viewport;
                        cx.notify();
                    }
                })
                .ok();
            });
        });
        view.load_history(cx);
        view
    }

    pub(crate) fn set_target(
        &mut self,
        data: RuntimeHostData,
        target: SeatViewTarget,
        seat_name: String,
        seat: Option<&RuntimeSeatView>,
        cx: &mut Context<Self>,
    ) {
        let selection_matches = selection_matches(target, seat, data.hull_seat_id());
        let run = seat.filter(|_| selection_matches).and_then(current_run);
        if selection_matches && self.target == target && self.run == run {
            self.data = data;
            self.seat_name = seat_name;
            cx.notify();
            return;
        }

        let target_changed = self.target != target;
        if target_changed {
            self.initial_history = InitialHistory::Pending;
        }
        self.data = data;
        self.target = target;
        self.seat_name = seat_name;
        self.run = run;
        self.history_lookup_allowed = selection_matches;
        self.error =
            (!selection_matches).then_some("Selected seat data does not match this transcript.");
        if target_changed {
            self.publish_context_usage(ContextUsage::of_seat(&self.data, target.seat, run), cx);
        }
        self.reset_history(cx);
    }

    /// A new owner makes late thumbnail reads from the old folder ineligible for the live row.
    pub(crate) fn invalidate_live_image_context(&mut self, cx: &mut Context<Self>) {
        self.reset_live_image_tracking();
        cx.notify();
    }

    /// Drops what is shown and reloads, so a cleared chat starts empty.
    pub(crate) fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.run = None;
        self.clear_context_usage(cx);
        self.reset_history(cx);
    }

    fn reset_history(&mut self, cx: &mut Context<Self>) {
        self.scroll_motion.cancel();
        self.pending_reveal = None;
        self.rewind = None;
        self.load_tasks.clear();
        self.copied.clear();
        self.code_scroll_controls = Rc::default();
        self.expanded_message_details.clear();
        self.expanded_relayed_messages.clear();
        self.expanded_tool_calls.clear();
        self.expanded_tool_groups.clear();
        self.question_answers.clear();
        self.run_descriptors.clear();
        self.live_failure = None;
        self.loaded_runs.clear();
        self.edit_rows(Vec::clear);
        self.navigator.selection = None;
        self.navigator.selected_index = None;
        self.navigator.hover = None;
        self.navigator.viewport = None;
        self.next_older_run_index = 0;
        self.history_load_state = TranscriptHistoryLoadState::NotLoaded;
        self.older_run_load_state = OlderRunLoadState::Idle;
        self.pending_run_refreshes.clear();
        self.follow_tail_run = None;
        self.provisional_drop_requested = None;
        self.provisional_drop_armed = None;
        self.history_reload_pending = false;
        self.list.reset(0);
        self.list.set_follow_mode(FollowMode::Tail);
        self.error_owner = std::sync::Arc::new(());
        self.failed_page = None;
        self.provisional_text.clear();
        self.reset_live_image_tracking();
        self.provisional_reasoning.clear();
        self.expanded_thinking.clear();
        self.provisional_attempt = None;
        self.provisional_sequence = 0;
        self.stream_task = None;
        self.active_run_waiting = false;
        self.tool_activity = None;
        self.tool_activity_task = None;
        self.load_history(cx);
        self.sync_error_toast(cx);
        cx.notify();
    }

    pub(crate) fn attach_started_run(&mut self, started: StartedRun, cx: &mut Context<Self>) {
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
        self.reset_for_started_run(&started, initial_activity, initial_attempt, cx);
        let target = self.target;
        let run = started.run;
        let mut activity = started.tool_activity;
        let provisional_activity = activity
            .as_mut()
            .filter(|activity| activity.snapshot().run == run)
            .map(|activity| activity.receiver_mut().clone());
        if let Some(activity) = activity {
            self.watch_tool_activity(activity, target, run, cx);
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
        initial_activity: Option<hull_runtime::ToolActivitySnapshot>,
        initial_attempt: AttemptId,
        cx: &mut Context<Self>,
    ) {
        self.scroll_motion.cancel();
        self.load_tasks.clear();
        let canceled_first_pages: Vec<_> = self
            .loaded_runs
            .iter()
            .filter(|loaded| loaded.page_load_state == TranscriptPageLoadState::LoadingFirstPage)
            .map(|loaded| loaded.metadata.run)
            .collect();
        for run in canceled_first_pages {
            self.remove_run(run);
        }
        for loaded in &mut self.loaded_runs {
            if loaded.page_load_state == TranscriptPageLoadState::LoadingNextPage {
                loaded.page_load_state = TranscriptPageLoadState::Loaded;
                self.pending_run_refreshes.push(loaded.metadata.run);
            }
        }
        self.run = Some(started.run);
        self.publish_context_usage(self.context_usage.previous(), cx);
        self.older_run_load_state = OlderRunLoadState::Idle;
        self.pending_run_refreshes.retain(|run| *run != started.run);
        self.follow_tail_run = None;
        self.provisional_drop_requested = None;
        self.provisional_drop_armed = None;
        self.history_reload_pending = false;
        self.remove_run(started.run);
        let metadata = SeatTranscriptRun {
            run: started.run,
            state: Some(hull_core::RunState::Running),
            error: None,
            task: started.task,
            user_messages: Vec::new(),
            started_at: hull_core::Timestamp::now(),
            fresh_start: None,
        };
        self.run_descriptors
            .retain(|descriptor| descriptor.run != started.run);
        self.run_descriptors.insert(0, metadata.clone());
        self.loaded_runs.push(LoadedTranscriptRun::new(metadata, 0));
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
        self.sync_error_toast(cx);
        self.copied.clear();
        self.provisional_text.clear();
        self.reset_live_image_tracking();
        self.provisional_reasoning.clear();
        self.remeasure_provisional_row();
        self.provisional_attempt = Some(initial_attempt);
        self.provisional_sequence = 0;
        self.tool_activity_task = None;
        self.live_shell = Rc::default();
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
        mut provisional: RunProvisionalReceiver,
        mut completion: tokio::sync::oneshot::Receiver<Result<hull_core::RunState, RuntimeError>>,
        provisional_activity: Option<
            tokio::sync::watch::Receiver<hull_runtime::ToolActivitySnapshot>,
        >,
        target: SeatViewTarget,
        run: RunId,
        cx: &mut Context<Self>,
    ) {
        self.stream_task = Some(cx.spawn(async move |this, cx| {
            let per_run_stream = provisional.is_per_run();
            if !per_run_stream {
                this.update(cx, |this, cx| {
                    this.recover_after_stream_lag(target, run, cx)
                })
                .ok();
            }
            let mut provisional_closed = false;
            // One tick per second however often the reply streams, so elapsed time keeps moving.
            let mut shell_tick = cx.background_executor().timer(LIVE_SHELL_TICK);
            loop {
                // Completion is terminal; settle published provisional state before refreshing rows.
                tokio::select! {
                    biased;
                    _ = &mut completion => {
                        Self::settle_provisional_stream(
                            &this,
                            cx,
                            &mut provisional,
                            provisional_activity.as_ref(),
                            target,
                            run,
                        );
                        this.update(cx, |this, cx| {
                            this.finish_run_stream(target, run, cx);
                        }).ok();
                        break;
                    }
                    event = provisional.recv(), if !provisional_closed => match event {
                        Some(RunProvisionalEvent::Delta(event)) => Self::apply_stream_event(
                            &this,
                            cx,
                            provisional_activity.as_ref(),
                            target,
                            run,
                            &event,
                        ),
                        Some(RunProvisionalEvent::Snapshot) => {
                            this.update(cx, |this, cx| {
                                this.refresh_live_response(target, run, cx);
                            }).ok();
                        }
                        None => {
                            // ActiveRun teardown closes this stream before completion is delivered.
                            provisional_closed = true;
                        },
                    },
                    () = &mut shell_tick => {
                        shell_tick = cx.background_executor().timer(LIVE_SHELL_TICK);
                        Self::refresh_live_shell(&this, cx, target, run).await;
                    }
                }
            }
        }));
    }

    fn settle_provisional_stream(
        this: &gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncApp,
        provisional: &mut RunProvisionalReceiver,
        provisional_activity: Option<
            &tokio::sync::watch::Receiver<hull_runtime::ToolActivitySnapshot>,
        >,
        target: SeatViewTarget,
        run: RunId,
    ) {
        loop {
            match provisional.try_recv() {
                Ok(RunProvisionalEvent::Delta(event)) => {
                    Self::apply_stream_event(this, cx, provisional_activity, target, run, &event)
                }
                Ok(RunProvisionalEvent::Snapshot) => {
                    this.update(cx, |this, cx| {
                        this.refresh_live_response(target, run, cx);
                    })
                    .ok();
                }
                Err(
                    tokio::sync::mpsc::error::TryRecvError::Empty
                    | tokio::sync::mpsc::error::TryRecvError::Disconnected,
                ) => break,
            }
        }
    }

    fn apply_stream_event(
        this: &gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncApp,
        provisional_activity: Option<
            &tokio::sync::watch::Receiver<hull_runtime::ToolActivitySnapshot>,
        >,
        target: SeatViewTarget,
        run: RunId,
        event: &hull_runtime::ProvisionalOutput,
    ) {
        let activity_attempt = provisional_activity.and_then(|activity| {
            if activity.is_closed() {
                return None;
            }
            let snapshot = activity.borrow();
            (snapshot.run == run).then_some(snapshot.attempt)
        });
        let event_run_matches = event.run == run;
        // The view or window may already be closed.
        this.update(cx, |this, cx| {
            this.apply_provisional_event(
                target,
                run,
                event_run_matches,
                activity_attempt,
                event,
                cx,
            );
        })
        .ok();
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
        let previous_attempt = self.provisional_attempt;
        if !append_provisional_output(
            &mut self.provisional_text,
            &mut self.provisional_attempt,
            &mut self.provisional_sequence,
            ProvisionalOutputEvent {
                starts_response: event.starts_response,
                run_matches: event_run_matches,
                active_attempt,
                attempt: event.attempt,
                sequence: event.sequence,
                delta: &event.text,
            },
        ) {
            return;
        }
        if event.starts_response || previous_attempt != Some(event.attempt) {
            self.reset_live_image_tracking();
            self.provisional_reasoning.clear();
        }
        self.provisional_reasoning
            .push_str(&presentation::without_control_and_bidi_keeping_lines(
                &event.reasoning,
            ));
        if let Some(usage) = event.context_usage {
            self.update_context_usage(usage, cx);
        }
        if !event.text.is_empty() {
            self.active_run_waiting = false;
        }
        self.remeasure_provisional_row();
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
        if self.update_live_response(target, run, cx) {
            self.refresh_run_content(run, cx);
            return;
        }
        self.publish_context_usage(self.context_usage.previous(), cx);
        self.provisional_text.clear();
        self.reset_live_image_tracking();
        self.provisional_reasoning.clear();
        self.remeasure_provisional_row();
        self.provisional_attempt = None;
        self.provisional_sequence = 0;
        self.refresh_run_content(run, cx);
    }

    fn refresh_live_response(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        cx: &mut Context<Self>,
    ) {
        if self.target != target || self.run != Some(run) {
            return;
        }
        let committed = self.data.runtime.take_response_commit(run);
        if !self.update_live_response(target, run, cx) {
            self.refresh_committed_response(target, run, cx);
        } else if committed {
            self.refresh_run_content(run, cx);
        }
    }

    fn refresh_committed_response(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        cx: &mut Context<Self>,
    ) {
        if self.target != target || self.run != Some(run) {
            return;
        }
        // The live reply stays on screen until its saved copy replaces it. A later provider
        // response can start while that page is loading, so only clear this sequence.
        self.provisional_drop_requested = Some(self.provisional_sequence);
        self.refresh_run_content(run, cx);
        cx.notify();
    }

    fn update_live_response(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.target != target || self.run != Some(run) {
            return false;
        }
        let Some(snapshot) = self.data.runtime.live_response(run) else {
            return false;
        };
        self.provisional_attempt = Some(snapshot.attempt);
        self.provisional_sequence = snapshot.sequence;
        self.active_run_waiting = snapshot.text.is_empty();
        self.provisional_text = snapshot.text;
        self.reset_live_image_tracking();
        self.provisional_reasoning =
            presentation::without_control_and_bidi_keeping_lines(&snapshot.reasoning);
        if let Some(usage) = snapshot.context_usage {
            self.update_context_usage(usage, cx);
        }
        self.remeasure_provisional_row();
        cx.notify();
        true
    }

    fn finish_run_stream(&mut self, target: SeatViewTarget, run: RunId, cx: &mut Context<Self>) {
        if self.target != target || self.run != Some(run) {
            return;
        }
        self.active_run_waiting = false;
        self.tool_activity = None;
        self.tool_activity_task = None;
        self.live_shell = Rc::default();
        self.provisional_drop_requested = Some(self.provisional_sequence);
        self.settle_context_usage(run, cx);
        self.refresh_run_content(run, cx);
    }

    pub(crate) fn context_usage(&self) -> ContextUsage {
        self.context_usage
    }

    /// Shows a finished run's last reading, including when the stream ended early.
    pub(crate) fn settle_context_usage(&mut self, run: RunId, cx: &mut Context<Self>) {
        let usage = self
            .data
            .runtime
            .context_usage(self.target.seat)
            .filter(|(reported, _)| *reported == run)
            .map_or(ContextUsageState::Unknown, |(_, usage)| usage);
        self.update_context_usage(usage, cx);
    }

    /// Shows a new reading, keeping a complete one as previous while the new one is unknown or
    /// incomplete.
    fn update_context_usage(&mut self, usage: ContextUsageState, cx: &mut Context<Self>) {
        let usage = match usage {
            ContextUsageState::Reported(snapshot)
                if complete_context_usage(snapshot)
                    || !self
                        .context_usage
                        .snapshot()
                        .is_some_and(complete_context_usage) =>
            {
                ContextUsage::Latest(snapshot)
            }
            ContextUsageState::Reported(_) | ContextUsageState::Unknown => {
                self.context_usage.previous()
            }
        };
        self.publish_context_usage(usage, cx);
    }

    pub(crate) fn clear_context_usage(&mut self, cx: &mut Context<Self>) {
        self.publish_context_usage(ContextUsage::Unknown, cx);
    }

    fn publish_context_usage(&mut self, usage: ContextUsage, cx: &mut Context<Self>) {
        if self.context_usage != usage {
            self.context_usage = usage;
            cx.emit(TranscriptEvent::ContextUsageChanged {
                target: self.target,
                usage,
            });
        }
    }

    fn edit_rows<R>(&mut self, edit: impl FnOnce(&mut Vec<TranscriptRow>) -> R) -> R {
        let edited = edit(Rc::make_mut(&mut self.rows));
        self.rows_version += 1;
        self.navigation_turns = navigator::turns(&self.rows);
        let ended = self
            .loaded_runs
            .iter()
            .filter(|loaded| {
                loaded
                    .metadata
                    .state
                    .is_some_and(|state| state != hull_core::RunState::Running)
                    && loaded.next_page().is_none()
            })
            .map(|loaded| loaded.metadata.run)
            .collect();
        self.tool_pairs = Rc::new(transcript_tool_pairs(&self.rows, &ended));
        self.tool_groups = Rc::new(presentation::ToolGroups::new(&self.rows, &self.tool_pairs));
        edited
    }

    fn remeasure_provisional_row(&self) {
        if let Some(index) = self.rows.len().checked_sub(1) {
            self.list.remeasure_items(index..index + 1);
        }
    }

    fn run_waiting(&self) -> bool {
        self.run.is_some()
            && self.active_run_waiting
            && self.provisional_text.is_empty()
            && !self.tool_activity_active()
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
        self.copied
            .show(target, |view: &mut Self| &mut view.copied, cx);
    }
}

fn current_run(seat: &RuntimeSeatView) -> Option<RunId> {
    match &seat.current_run {
        Ok(Some(run)) => Some(*run),
        Ok(None)
        | Err(ViewError::Unavailable)
        | Err(ViewError::Unsupported)
        | Err(ViewError::Unknown) => None,
    }
}

fn selection_matches(
    target: SeatViewTarget,
    seat: Option<&RuntimeSeatView>,
    hull_seat: hull_core::SeatId,
) -> bool {
    match seat {
        Some(seat) => target.project == Some(seat.project) && target.seat == seat.seat,
        None => target.project.is_none() && target.seat == hull_seat,
    }
}

#[derive(Clone, Copy)]
struct ProvisionalOutputEvent<'a> {
    starts_response: bool,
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
    if !event.run_matches
        || event
            .active_attempt
            .is_some_and(|active| active != event.attempt)
        || event.sequence <= *last_sequence
    {
        return false;
    }
    if event.starts_response || *displayed_attempt != Some(event.attempt) {
        text.clear();
    }
    *displayed_attempt = Some(event.attempt);
    *last_sequence = event.sequence;
    text.push_str(event.delta);
    true
}

fn apply_activity_attempt_change(
    text: &mut String,
    displayed_attempt: &mut Option<AttemptId>,
    active_attempt: AttemptId,
) {
    if *displayed_attempt != Some(active_attempt) {
        text.clear();
    }
    *displayed_attempt = Some(active_attempt);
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
