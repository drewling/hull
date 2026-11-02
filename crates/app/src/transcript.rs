//! Bounded, virtualized transcript for one selected seat run.
mod activity;
#[cfg(feature = "offscreen-capture")]
pub(crate) mod capture;
#[cfg(test)]
mod copy_tests;
mod toolbar;
mod undo;

use gpui::{
    ClipboardItem, Context, FocusHandle, FollowMode, InteractiveElement, ListAlignment, ListState,
    Render, ScrollHandle, StatefulInteractiveElement, Task, Window, div, list, point, prelude::*,
    px,
};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};
use hull_core::{
    AttemptId, ContentBlock, Message, Role, RunId, SeatView as RuntimeSeatView, TranscriptCursor,
    ViewAvailability,
};
use hull_runtime::{CommandReceipt, RuntimeError, TranscriptContentPage, TranscriptMessageBlock};
use std::{collections::HashMap, time::Duration};
use tokio::sync::broadcast;

use crate::{
    seat_view::SeatViewTarget,
    shell::runtime_data::{ProjectLoadError, RuntimeProjectData, StartedRun},
    theme::{CHAT_COLUMN_MAX_WIDTH, Theme},
};

pub(crate) fn undo_confirmation_tab_bindings() -> [gpui::KeyBinding; 2] {
    undo::undo_confirmation_tab_bindings()
}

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
    blocks: Vec<TranscriptMessageBlock>,
    next_cursor: Option<TranscriptCursor>,
    list: ListState,
    load_task: Option<Task<()>>,
    request_generation: u64,
    page_load_state: TranscriptPageLoadState,
    error: Option<&'static str>,
    copied_target: Option<TranscriptCopyTarget>,
    copy_generation: u64,
    copy_task: Option<Task<()>>,
    code_scroll_controls: HashMap<TranscriptCopyTarget, TranscriptCodeScrollControl>,
    provisional_text: String,
    provisional_attempt: Option<AttemptId>,
    provisional_sequence: u64,
    stream_task: Option<Task<()>>,
    active_run_waiting: bool,
    tool_activity: Option<hull_runtime::ToolActivitySnapshot>,
    tool_activity_task: Option<Task<()>>,
    tool_activity_generation: u64,
    undo_phase: UndoPhase,
    undo_file_count: Option<usize>,
    undo_check_error: Option<String>,
    undo_result: Option<Result<hull_runtime::ProjectUndoResult, String>>,
    #[cfg(test)]
    undo_dispatch_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(test)]
    undo_activation_capture_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(test)]
    undo_button_click_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    undo_generation: u64,
    undo_task: Option<Task<()>>,
    undo_button_focus: FocusHandle,
    undo_confirm_focus: FocusHandle,
    undo_cancel_focus: FocusHandle,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum UndoPhase {
    #[default]
    Disabled,
    Checking,
    Ready,
    Confirming,
    Restoring,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum TranscriptPageLoadState {
    #[default]
    NotLoaded,
    LoadingFirstPage,
    Loaded,
    LoadingNextPage,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum TranscriptCopyTarget {
    Message(u64),
    Code { sequence: u64, index: usize },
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
        undo_button_focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let selection_matches = selection_matches(data.project(), target, &seat);
        let run = selection_matches.then(|| current_run(&seat)).flatten();
        let history_lookup_allowed = selection_matches && known_no_current_run(&seat);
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
            blocks: Vec::new(),
            next_cursor: None,
            list: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW)),
            load_task: None,
            request_generation: 0,
            page_load_state: TranscriptPageLoadState::NotLoaded,
            error: (!selection_matches)
                .then_some("Selected seat data does not match this transcript."),
            copied_target: None,
            copy_generation: 0,
            copy_task: None,
            code_scroll_controls: HashMap::new(),
            provisional_text: String::new(),
            provisional_attempt: None,
            provisional_sequence: 0,
            stream_task: None,
            active_run_waiting: false,
            tool_activity: None,
            tool_activity_task: None,
            tool_activity_generation: 0,
            undo_phase: if history_lookup_allowed {
                UndoPhase::Ready
            } else {
                UndoPhase::Disabled
            },
            undo_file_count: None,
            undo_check_error: None,
            undo_result: None,
            #[cfg(test)]
            undo_dispatch_count: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            #[cfg(test)]
            undo_activation_capture_count: std::sync::Arc::new(
                std::sync::atomic::AtomicUsize::new(0),
            ),
            #[cfg(test)]
            undo_button_click_count: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            undo_generation: 0,
            undo_task: None,
            undo_button_focus,
            undo_confirm_focus: cx.focus_handle().tab_stop(true),
            undo_cancel_focus: cx.focus_handle().tab_stop(true),
        };
        view.list.set_follow_mode(FollowMode::Tail);
        #[cfg(feature = "offscreen-capture")]
        if capture::install(&mut view, cx) {
            return view;
        }
        view.load_next_page(cx);
        view.refresh_undo_availability(cx);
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
        let history_lookup_allowed = selection_matches && known_no_current_run(&seat);
        let undo_state_changed = self.target != target || self.run != run;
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
        self.data = data;
        self.target = target;
        self.seat_name = seat.display_name;
        self.run = run;
        self.history_lookup_allowed = history_lookup_allowed;
        self.undo_phase = if history_lookup_allowed {
            UndoPhase::Ready
        } else {
            UndoPhase::Disabled
        };
        self.blocks.clear();
        self.next_cursor = None;
        self.list.reset(0);
        self.list.set_follow_mode(FollowMode::Tail);
        self.page_load_state = TranscriptPageLoadState::NotLoaded;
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
        self.undo_task = None;
        self.undo_generation = self.undo_generation.wrapping_add(1);
        self.undo_result = None;
        if undo_state_changed {
            self.undo_file_count = None;
            self.undo_check_error = None;
        }
        self.load_next_page(cx);
        if undo_state_changed {
            self.refresh_undo_availability(cx);
        }
        cx.notify();
    }

    pub(crate) fn set_theme(&mut self, theme: &Theme, cx: &mut Context<Self>) {
        self.theme = *theme;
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
        initial_activity: Option<hull_runtime::ToolActivitySnapshot>,
        initial_attempt: AttemptId,
        cx: &mut Context<Self>,
    ) {
        self.request_generation = self.request_generation.wrapping_add(1);
        self.load_task = None;
        self.run = Some(started.run);
        self.history_lookup_allowed = false;
        self.undo_phase = UndoPhase::Disabled;
        self.undo_file_count = None;
        self.undo_check_error = None;
        self.undo_result = None;
        self.undo_task = None;
        self.undo_generation = self.undo_generation.wrapping_add(1);
        self.blocks.clear();
        self.code_scroll_controls.clear();
        self.next_cursor = None;
        self.list.reset(0);
        self.page_load_state = TranscriptPageLoadState::NotLoaded;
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
        self.load_next_page(cx);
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
        self.blocks.clear();
        self.code_scroll_controls.clear();
        self.next_cursor = None;
        self.page_load_state = TranscriptPageLoadState::NotLoaded;
        self.list.reset(0);
        self.load_next_page(cx);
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
        self.blocks.clear();
        self.code_scroll_controls.clear();
        self.next_cursor = None;
        self.page_load_state = TranscriptPageLoadState::NotLoaded;
        self.list.reset(0);
        self.load_next_page(cx);
    }

    fn load_next_page(&mut self, cx: &mut Context<Self>) {
        if self.page_load_state.is_loading() {
            return;
        }
        let Some(run) = self.run else {
            if !self.history_lookup_allowed {
                self.page_load_state = TranscriptPageLoadState::NotLoaded;
                return;
            }
            let target = self.target;
            let request_generation = self.request_generation;
            let seat = target.seat;
            let data = self.data.clone();
            self.page_load_state = self.page_load_state.begin_loading();
            self.error = None;
            self.load_task = Some(cx.spawn(async move |this, cx| {
                let result = match data.load_latest_run_for_seat(seat).await {
                    Ok(Some(run)) => data
                        .load_transcript_content_page(run, None)
                        .await
                        .map(|page| Some((run, page))),
                    Ok(None) => Ok(None),
                    Err(error) => Err(error),
                };
                let _ = this.update(cx, |this, cx| {
                    if this.target != target || this.request_generation != request_generation {
                        return;
                    }
                    this.page_load_state = TranscriptPageLoadState::NotLoaded;
                    match result {
                        Ok(Some((run, page))) => {
                            this.run = Some(run);
                            this.accept_page(page, cx);
                        }
                        Ok(None) => this.page_load_state = TranscriptPageLoadState::Loaded,
                        Err(error) => this.error = Some(transcript_error_copy(&error)),
                    }
                    cx.notify();
                });
            }));
            cx.notify();
            return;
        };
        if self.page_load_state.first_page_loaded() && self.next_cursor.is_none() {
            return;
        }

        let cursor = self.next_cursor;
        let target = self.target;
        let request_generation = self.request_generation;
        let data = self.data.clone();
        let loading_next_page = self.page_load_state.first_page_loaded();
        self.page_load_state = self.page_load_state.begin_loading();
        self.error = None;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_transcript_content_page(run, cursor).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target
                    || this.run != Some(run)
                    || this.request_generation != request_generation
                {
                    return;
                }
                match result {
                    Ok(page) => this.accept_page(page, cx),
                    Err(error) => {
                        this.page_load_state = if loading_next_page {
                            TranscriptPageLoadState::Loaded
                        } else {
                            TranscriptPageLoadState::NotLoaded
                        };
                        this.error = Some(transcript_error_copy(&error));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn refresh_from_durable_event(&mut self, cx: &mut Context<Self>) {
        self.request_generation = self.request_generation.wrapping_add(1);
        self.load_task = None;
        self.blocks.clear();
        self.code_scroll_controls.clear();
        self.next_cursor = None;
        self.list.reset(0);
        self.page_load_state = TranscriptPageLoadState::NotLoaded;
        self.error = None;
        self.load_next_page(cx);
        cx.notify();
    }

    fn accept_page(&mut self, page: TranscriptContentPage, cx: &mut Context<Self>) {
        if page.project != self.target.project || Some(page.run) != self.run {
            self.error = Some("This transcript page no longer matches the selected seat.");
            return;
        }
        let start = self.blocks.len();
        let count = page.blocks.len();
        self.prepare_code_scroll_controls(&page.blocks, cx);
        self.blocks.extend(page.blocks);
        if count > 0 {
            self.list.splice(start..start, count);
        }
        self.next_cursor = page.next_cursor;
        self.page_load_state = TranscriptPageLoadState::Loaded;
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
        if !self.page_load_state.first_page_loaded() {
            if self.run.is_none() && !self.page_load_state.is_loading() {
                return None;
            }
            return Some(match (self.run.is_some(), self.history_lookup_allowed) {
                (true, _) => "Loading transcript".to_owned(),
                (false, true) => "Loading latest transcript".to_owned(),
                (false, false) => "No current run".to_owned(),
            });
        }
        if self.blocks.is_empty() {
            return None;
        }
        transcript_truncation_notice(self.next_cursor.is_some()).map(str::to_owned)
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

    fn render_content(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
        weak: &gpui::WeakEntity<Self>,
    ) -> gpui::Div {
        if self.run.is_none() {
            return self.render_no_run_content(theme);
        }
        if self.blocks.is_empty() {
            if self.run_waiting() {
                return Self::render_run_waiting(theme);
            }
            if self.tool_activity_active() {
                return Self::render_tool_waiting(theme);
            }
            if self.page_load_state.is_loading() && self.provisional_text.is_empty() {
                return div()
                    .flex_1()
                    .p_4()
                    .text_color(theme.text_muted)
                    .child("Loading transcript entries…");
            }
            if self.provisional_text.is_empty() {
                return self.render_empty_content(theme, cx);
            }
        }
        self.render_transcript_rows(theme, weak)
    }

    fn render_no_run_content(&self, theme: &Theme) -> gpui::Div {
        if self.run.is_none() && self.page_load_state.is_loading() {
            return div()
                .flex_1()
                .p_4()
                .text_color(theme.text_muted)
                .child("Loading latest transcript…");
        }
        if self.run.is_none() {
            if self.error.is_none() {
                return div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(div().text_color(theme.text).child("Not started yet"))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "Send work to {} and the conversation shows here.",
                                self.seat_name
                            )),
                    );
            }
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.text_muted)
                .child(self.error.unwrap_or(if self.history_lookup_allowed {
                    "No completed run is available for this seat."
                } else {
                    "No transcript is available because this seat has no current run."
                }));
        }
        div()
    }

    fn render_run_waiting(theme: &Theme) -> gpui::Div {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(theme.text_muted)
            .child(crate::waiting_mark::waiting_mark(
                crate::theme::WAITING_MARK_HERO_SIZE,
                theme,
                false,
            ))
            .child(
                div()
                    .id("transcript-run-waiting-status")
                    .role(gpui::Role::Status)
                    .child("Working…"),
            )
    }

    fn render_tool_waiting(theme: &Theme) -> gpui::Div {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(theme.text_muted)
            .child(crate::waiting_mark::waiting_mark(
                crate::theme::WAITING_MARK_HERO_SIZE,
                theme,
                false,
            ))
            .child(
                div()
                    .id("transcript-tool-activity-status")
                    .role(gpui::Role::Status)
                    .child("Using a tool…"),
            )
    }

    fn render_empty_content(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut empty = div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(theme.text_muted)
            .child(self.error.unwrap_or("No transcript entries yet."));
        if self.error.is_some() {
            empty = empty.child(
                Button::new("transcript-retry")
                    .label("Retry")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.load_next_page(cx))),
            );
        }
        empty
    }

    fn render_transcript_rows(&self, theme: &Theme, weak: &gpui::WeakEntity<Self>) -> gpui::Div {
        let blocks = self.blocks.clone();
        let provisional_text = self.provisional_text.clone();
        let row_theme = *theme;
        let weak = weak.clone();
        let copied_target = self.copied_target;
        let code_scroll_controls = self.code_scroll_controls.clone();
        let mut content = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .justify_center()
            .child(
                chat_column().child(
                    list(self.list.clone(), move |index, window, _| {
                        blocks.get(index).map_or_else(
                            || div().into_any(),
                            |block| {
                                render_block(
                                    block,
                                    &row_theme,
                                    &weak,
                                    copied_target,
                                    &code_scroll_controls,
                                    window,
                                )
                                .into_any()
                            },
                        )
                    })
                    .w_full()
                    .h_full(),
                ),
            );
        if !provisional_text.is_empty() {
            content = content.child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(render_provisional(&provisional_text, &row_theme)),
            );
        }
        content
    }

    fn prepare_code_scroll_controls(
        &mut self,
        blocks: &[TranscriptMessageBlock],
        cx: &mut Context<Self>,
    ) {
        for block in blocks {
            let body = message_text(&block.message);
            let mut code_index = 0;
            for segment in transcript_segments(&body) {
                if matches!(segment, TranscriptSegment::Code(_)) {
                    let target = TranscriptCopyTarget::Code {
                        sequence: block.sequence,
                        index: code_index,
                    };
                    self.code_scroll_controls.entry(target).or_insert_with(|| {
                        TranscriptCodeScrollControl {
                            scroll: ScrollHandle::new(),
                            focus: cx.focus_handle().tab_stop(true),
                        }
                    });
                    code_index += 1;
                }
            }
        }
    }
}

impl Render for TranscriptView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let weak = cx.entity().downgrade();
        div()
            .id("transcript-view")
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .child(self.render_toolbar(&theme, cx))
            .children(self.render_undo_feedback(window, &theme, cx))
            .child(self.render_content(&theme, cx, &weak))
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

fn known_no_current_run(seat: &RuntimeSeatView) -> bool {
    matches!(seat.current_run, ViewAvailability::Available(None))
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

fn render_block(
    block: &TranscriptMessageBlock,
    theme: &Theme,
    weak: &gpui::WeakEntity<TranscriptView>,
    copied_target: Option<TranscriptCopyTarget>,
    code_scroll_controls: &HashMap<TranscriptCopyTarget, TranscriptCodeScrollControl>,
    window: &Window,
) -> gpui::Div {
    let role = role_label(block.message.role());
    let body = message_text(&block.message);
    let render_context = TranscriptRenderContext {
        theme,
        weak,
        copied_target,
        code_scroll_controls,
        window,
    };
    let rendered_message = render_message_content(block.sequence, &body, role, &render_context);
    let message_target = TranscriptCopyTarget::Message(block.sequence);
    let message_copy = transcript_copy_button(
        format!("transcript-message-copy-{}", block.sequence),
        "Copy message",
        message_copy_accessibility_label(role, block.sequence),
        body,
        message_target,
        weak,
    );
    let message_copy = transcript_copy_action(
        message_copy,
        copied_target == Some(message_target),
        theme,
        format!("transcript-message-copy-{}-status", block.sequence),
    );
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::SM))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child(role),
                )
                .child(message_copy),
        )
        .child(rendered_message)
}

struct TranscriptRenderContext<'a> {
    theme: &'a Theme,
    weak: &'a gpui::WeakEntity<TranscriptView>,
    copied_target: Option<TranscriptCopyTarget>,
    code_scroll_controls: &'a HashMap<TranscriptCopyTarget, TranscriptCodeScrollControl>,
    window: &'a Window,
}

fn render_message_content(
    sequence: u64,
    body: &str,
    role: &str,
    context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let mut message_content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::SM));
    let mut code_index = 0;
    for segment in transcript_segments(body) {
        match segment {
            TranscriptSegment::Text(text) if !text.is_empty() => {
                message_content = message_content.child(
                    div()
                        .w_full()
                        .text_size(px(crate::theme::BODY_SIZE))
                        .text_color(context.theme.text)
                        .child(text),
                );
            }
            TranscriptSegment::Text(_) => {}
            TranscriptSegment::Code(code) => {
                message_content = message_content
                    .child(render_code_block(sequence, code_index, code, role, context));
                code_index += 1;
            }
        }
    }
    message_content
}

fn render_code_block(
    sequence: u64,
    code_index: usize,
    code: String,
    role: &str,
    context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let target = TranscriptCopyTarget::Code {
        sequence,
        index: code_index,
    };
    let copied = context.copied_target == Some(target);
    let id = format!("transcript-code-copy-{sequence}-{code_index}");
    let button = transcript_copy_button(
        id.clone(),
        "Copy code",
        code_copy_accessibility_label(role, code_index),
        code.clone(),
        target,
        context.weak,
    );
    let copy_action = transcript_copy_action(button, copied, context.theme, format!("{id}-status"));
    let scroll = context.code_scroll_controls.get(&target);
    let code_view = render_code_viewport(sequence, code_index, role, code, scroll, context);

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .bg(context.theme.raised)
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::SM))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(crate::theme::META_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(context.theme.text_muted)
                        .child("Code"),
                )
                .child(copy_action),
        )
        .child(code_view)
}

fn code_region_accessibility_label(role: &str, code_index: usize) -> String {
    format!("Code block {} from {role}", code_index + 1)
}

fn render_code_viewport(
    sequence: u64,
    code_index: usize,
    role: &str,
    code: String,
    control: Option<&TranscriptCodeScrollControl>,
    context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let viewport = div()
        .id(format!("transcript-code-scroll-{sequence}-{code_index}"))
        .w_full()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .whitespace_nowrap()
        .text_size(px(crate::theme::BODY_SIZE))
        .font_family("monospace")
        .text_color(context.theme.text);
    let viewport = if let Some(control) = control {
        let focus = &control.focus;
        let border_color = if focus.is_focused(context.window) {
            context.theme.focus
        } else {
            context.theme.border
        };
        let scroll_handle = control.scroll.clone();
        viewport
            .track_scroll(&control.scroll)
            .track_focus(focus)
            .tab_stop(true)
            .role(gpui::Role::Group)
            .aria_label(code_region_accessibility_label(role, code_index))
            .aria_description("Use Left and Right Arrow keys to scroll this code block.")
            .border_1()
            .border_color(border_color)
            .on_key_down(move |event, window, cx| {
                scroll_code_viewport(event, &scroll_handle, window, cx);
            })
            .child(code)
            .into_any_element()
    } else {
        viewport.child(code).into_any_element()
    };
    div().w_full().child(viewport)
}

fn scroll_code_viewport(
    event: &gpui::KeyDownEvent,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let max_offset = scroll.max_offset().x;
    if max_offset <= px(0.) {
        return;
    }
    let current = scroll.offset();
    let Some(next_x) = next_code_scroll_offset(
        event.keystroke.key.as_str(),
        current.x,
        max_offset,
        px(crate::theme::BODY_SIZE * 4.),
    ) else {
        return;
    };
    scroll.set_offset(point(next_x, current.y));
    window.prevent_default();
    cx.stop_propagation();
}

fn next_code_scroll_offset(
    key: &str,
    current: gpui::Pixels,
    max_offset: gpui::Pixels,
    step: gpui::Pixels,
) -> Option<gpui::Pixels> {
    let leftmost = -max_offset;
    match key {
        "left" => {
            let next = current + step;
            Some(if next > px(0.) { px(0.) } else { next })
        }
        "right" => {
            let next = current - step;
            Some(if next < leftmost { leftmost } else { next })
        }
        "home" => Some(px(0.)),
        "end" => Some(leftmost),
        _ => None,
    }
}

fn transcript_copy_button(
    id: String,
    visible_label: &'static str,
    accessible_label: String,
    text: String,
    target: TranscriptCopyTarget,
    weak: &gpui::WeakEntity<TranscriptView>,
) -> Button {
    let selector = id.clone();
    Button::new(id)
        .debug_selector(move || selector.clone())
        .label(visible_label)
        .accessibility_label(accessible_label)
        .small()
        .ghost()
        .on_click({
            let weak = weak.clone();
            move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                let _ = weak.update(cx, |this, cx| this.show_copied(target, cx));
            }
        })
}

fn transcript_copy_action(
    button: Button,
    copied: bool,
    theme: &Theme,
    status_id: String,
) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(crate::theme::spacing::XS))
        .child(button)
        .child(
            div()
                .id(status_id)
                .w(px(crate::theme::META_SIZE * 4.5))
                .whitespace_nowrap()
                .text_size(px(crate::theme::META_SIZE))
                .text_color(theme.text_muted)
                .role(gpui::Role::Status)
                .child(if copied { "Copied" } else { "" }),
        )
}

fn message_copy_accessibility_label(role: &str, sequence: u64) -> String {
    format!("Copy message {sequence} from {role}")
}

fn code_copy_accessibility_label(role: &str, code_index: usize) -> String {
    format!("Copy code block {} from {role}", code_index + 1)
}

#[derive(Debug, Eq, PartialEq)]
enum TranscriptSegment {
    Text(String),
    Code(String),
}

fn transcript_segments(text: &str) -> Vec<TranscriptSegment> {
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let mut segments = Vec::new();
    let mut plain_text = String::new();
    let mut index = 0;

    while index < lines.len() {
        let Some((marker, fence_length)) = opening_fence(lines[index]) else {
            plain_text.push_str(lines[index]);
            index += 1;
            continue;
        };

        let mut code = String::new();
        let mut closing = index + 1;
        while closing < lines.len() && !closing_fence(lines[closing], marker, fence_length) {
            code.push_str(lines[closing]);
            closing += 1;
        }
        if closing == lines.len() {
            plain_text.push_str(&lines[index..].concat());
            break;
        }

        if !plain_text.is_empty() {
            segments.push(TranscriptSegment::Text(std::mem::take(&mut plain_text)));
        }
        if code.ends_with("\r\n") {
            code.truncate(code.len() - 2);
        } else if code.ends_with('\n') {
            code.truncate(code.len() - 1);
        }
        segments.push(TranscriptSegment::Code(code));
        index = closing + 1;
    }

    if !plain_text.is_empty() {
        segments.push(TranscriptSegment::Text(plain_text));
    }
    if segments.is_empty() {
        segments.push(TranscriptSegment::Text(text.to_owned()));
    }
    segments
}

fn opening_fence(line: &str) -> Option<(u8, usize)> {
    let line = line.trim_end_matches('\n').trim_end_matches('\r');
    let indentation = line.bytes().take_while(|byte| *byte == b' ').count();
    if indentation > 3 {
        return None;
    }
    let remainder = &line[indentation..];
    let marker = *remainder.as_bytes().first()?;
    if marker != b'`' && marker != b'~' {
        return None;
    }
    let fence_length = remainder.bytes().take_while(|byte| *byte == marker).count();
    if fence_length < 3 || (marker == b'`' && remainder[fence_length..].contains('`')) {
        return None;
    }
    Some((marker, fence_length))
}

fn closing_fence(line: &str, marker: u8, opening_length: usize) -> bool {
    let line = line.trim_end_matches('\n').trim_end_matches('\r');
    let indentation = line.bytes().take_while(|byte| *byte == b' ').count();
    if indentation > 3 {
        return false;
    }
    let remainder = &line[indentation..];
    let closing_length = remainder.bytes().take_while(|byte| *byte == marker).count();
    closing_length >= opening_length && remainder[closing_length..].trim().is_empty()
}

fn render_provisional(text: &str, theme: &Theme) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .px_4()
        .py_3()
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child("Assistant · responding"),
        )
        .child(
            div()
                .w_full()
                .text_size(px(13.))
                .text_color(theme.text)
                .child(text.to_owned()),
        )
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::System => "System",
        Role::User => "You",
        Role::Assistant => "Assistant",
        Role::Tool => "Tool",
    }
}

fn transcript_truncation_notice(has_more: bool) -> Option<&'static str> {
    has_more.then_some("More transcript entries are available.")
}

fn message_text(message: &Message) -> String {
    let mut parts = Vec::new();
    append_content(&mut parts, message.content());
    if parts.is_empty() {
        "No text content".to_owned()
    } else {
        parts.join("\n")
    }
}

fn append_content(parts: &mut Vec<String>, content: &[ContentBlock]) {
    for block in content {
        match block {
            ContentBlock::Text { text } => parts.push(text.clone()),
            ContentBlock::Image { .. } => parts.push("Image attachment".to_owned()),
            ContentBlock::ToolCall(call) => parts.push(format!("Tool call: {}", call.name())),
            ContentBlock::ToolResult(result) => match result.outcome() {
                hull_core::ToolOutcome::Success { content } => append_content(parts, content),
                hull_core::ToolOutcome::Error { message, .. } => {
                    parts.push(format!("Tool error: {message}"));
                }
                hull_core::ToolOutcome::Denied { reason } => {
                    parts.push(format!("Tool denied: {reason}"));
                }
                hull_core::ToolOutcome::Unknown { reason } => {
                    parts.push(format!("Tool result unavailable: {reason}"));
                }
                hull_core::ToolOutcome::Cancelled => parts.push("Tool call cancelled".to_owned()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ActiveRunWaitingState, ProvisionalOutputEvent, TranscriptSegment,
        append_provisional_output, apply_activity_attempt_change, message_text, role_label,
        should_show_active_run_waiting, transcript_segments, transcript_truncation_notice,
    };
    use hull_core::{AttemptId, ContentBlock, Message, MessageId, Role};

    #[test]
    fn transcript_text_keeps_multiline_content_and_marks_non_text_blocks() {
        let message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![
                ContentBlock::Text {
                    text: "first line\nsecond line".to_owned(),
                },
                ContentBlock::Image {
                    artifact: hull_core::ArtifactRef {
                        path: hull_core::ProjectRelativePath::new("images/test.png")
                            .expect("valid project-relative path"),
                        content_hash: hull_core::ContentHash::sha256(b"image"),
                        media_type: Some("image/png".to_owned()),
                    },
                },
            ],
        );
        assert_eq!(
            message_text(&message),
            "first line\nsecond line\nImage attachment"
        );
    }

    #[test]
    fn transcript_role_labels_are_plain_and_user_facing() {
        assert_eq!(role_label(Role::User), "You");
        assert_eq!(role_label(Role::Assistant), "Assistant");
    }

    #[test]
    fn transcript_fences_preserve_unclosed_text_and_parse_tilde_crlf_blocks() {
        assert_eq!(
            transcript_segments("before\r\n~~~~rust\r\nline\r\n~~~~~\r\nafter\r\n"),
            vec![
                TranscriptSegment::Text("before\r\n".to_owned()),
                TranscriptSegment::Code("line".to_owned()),
                TranscriptSegment::Text("after\r\n".to_owned()),
            ]
        );
        assert_eq!(
            transcript_segments("plain\n```rust\nnot closed"),
            vec![TranscriptSegment::Text(
                "plain\n```rust\nnot closed".to_owned()
            )]
        );
    }

    #[test]
    fn transcript_truncation_notice_only_appears_when_more_entries_exist() {
        assert_eq!(transcript_truncation_notice(false), None);
        assert_eq!(
            transcript_truncation_notice(true),
            Some("More transcript entries are available.")
        );
    }

    #[test]
    fn active_run_mark_only_appears_before_output_during_an_active_run() {
        assert!(should_show_active_run_waiting(
            ActiveRunWaitingState::WaitingForOutput
        ));
        for state in [
            ActiveRunWaitingState::NoRun,
            ActiveRunWaitingState::NotWaiting,
            ActiveRunWaitingState::HasOutput,
            ActiveRunWaitingState::UsingTool,
        ] {
            assert!(!should_show_active_run_waiting(state));
        }
    }

    #[test]
    fn provisional_output_resets_text_and_sequence_on_attempt_change() {
        let earlier = AttemptId::new();
        let current = AttemptId::new();

        let mut text = "superseded output".to_owned();
        let mut displayed_attempt = Some(earlier);
        let mut last_sequence = 4;
        assert!(append_provisional_output(
            &mut text,
            &mut displayed_attempt,
            &mut last_sequence,
            ProvisionalOutputEvent {
                run_matches: true,
                active_attempt: Some(current),
                attempt: current,
                sequence: 1,
                delta: "new attempt",
            },
        ));
        assert_eq!(text, "new attempt");
        assert_eq!(displayed_attempt, Some(current));
        assert_eq!(last_sequence, 1);
        assert!(!append_provisional_output(
            &mut text,
            &mut displayed_attempt,
            &mut last_sequence,
            ProvisionalOutputEvent {
                run_matches: true,
                active_attempt: Some(current),
                attempt: earlier,
                sequence: 5,
                delta: "stale output",
            },
        ));
        assert_eq!(text, "new attempt");
        assert!(!append_provisional_output(
            &mut text,
            &mut displayed_attempt,
            &mut last_sequence,
            ProvisionalOutputEvent {
                run_matches: false,
                active_attempt: None,
                attempt: current,
                sequence: 2,
                delta: "wrong run",
            },
        ));
        assert_eq!(text, "new attempt");
    }

    #[test]
    fn activity_attempt_change_resets_sequence_before_new_stream_output() {
        let earlier = AttemptId::new();
        let current = AttemptId::new();
        let mut text = "superseded output".to_owned();
        let mut displayed_attempt = Some(earlier);
        let mut last_sequence = 4;

        apply_activity_attempt_change(
            &mut text,
            &mut displayed_attempt,
            &mut last_sequence,
            current,
        );
        assert_eq!(text, "");
        assert_eq!(displayed_attempt, Some(current));
        assert_eq!(last_sequence, 0);
        assert!(append_provisional_output(
            &mut text,
            &mut displayed_attempt,
            &mut last_sequence,
            ProvisionalOutputEvent {
                run_matches: true,
                active_attempt: Some(current),
                attempt: current,
                sequence: 1,
                delta: "current output",
            },
        ));
        assert_eq!(text, "current output");
        assert_eq!(last_sequence, 1);
    }

    #[test]
    fn provisional_output_accepts_restarted_sequence_within_same_attempt() {
        let attempt = AttemptId::new();

        let mut text = "first call".to_owned();
        let mut displayed_attempt = Some(attempt);
        let mut last_sequence = 3;
        assert!(append_provisional_output(
            &mut text,
            &mut displayed_attempt,
            &mut last_sequence,
            ProvisionalOutputEvent {
                run_matches: true,
                active_attempt: Some(attempt),
                attempt,
                sequence: 1,
                delta: " then second call",
            },
        ));
        assert_eq!(text, "first call then second call");
        assert_eq!(last_sequence, 1);
        assert!(append_provisional_output(
            &mut text,
            &mut displayed_attempt,
            &mut last_sequence,
            ProvisionalOutputEvent {
                run_matches: true,
                active_attempt: Some(attempt),
                attempt,
                sequence: 2,
                delta: " plus another delta",
            },
        ));
        assert_eq!(text, "first call then second call plus another delta");
        assert_eq!(last_sequence, 2);
    }
}
