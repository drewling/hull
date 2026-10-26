//! Bounded, virtualized transcript for one selected seat run.
mod undo;

use gpui::{
    Context, FocusHandle, FollowMode, ListAlignment, ListState, Render, Task, Window, div, list,
    prelude::*, px,
};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};
use hull_core::{
    ContentBlock, Message, Role, RunId, SeatView as RuntimeSeatView, TranscriptCursor,
    ViewAvailability,
};
use hull_runtime::{CommandReceipt, RuntimeError, TranscriptContentPage, TranscriptMessageBlock};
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
    run: Option<RunId>,
    history_lookup_allowed: bool,
    blocks: Vec<TranscriptMessageBlock>,
    next_cursor: Option<TranscriptCursor>,
    list: ListState,
    load_task: Option<Task<()>>,
    request_generation: u64,
    loading: bool,
    error: Option<&'static str>,
    first_page_loaded: bool,
    provisional_text: String,
    provisional_sequence: u64,
    stream_task: Option<Task<()>>,
    undo_phase: UndoPhase,
    undo_file_count: Option<usize>,
    undo_check_error: Option<String>,
    undo_result: Option<Result<hull_runtime::ProjectUndoResult, String>>,
    #[cfg(test)]
    undo_dispatch_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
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

impl TranscriptView {
    #[allow(clippy::needless_pass_by_value)] // Matches the shared SeatView child contract.
    pub(crate) fn new(
        data: RuntimeProjectData,
        target: SeatViewTarget,
        seat: RuntimeSeatView,
        undo_button_focus: FocusHandle,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let selection_matches = selection_matches(data.project(), target, &seat);
        let run = selection_matches.then(|| current_run(&seat)).flatten();
        let history_lookup_allowed = selection_matches && known_no_current_run(&seat);
        let mut view = Self {
            data,
            target,
            seat_name: seat.display_name.clone(),
            run,
            history_lookup_allowed,
            blocks: Vec::new(),
            next_cursor: None,
            list: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW)),
            load_task: None,
            request_generation: 0,
            loading: false,
            error: (!selection_matches)
                .then_some("Selected seat data does not match this transcript."),
            first_page_loaded: false,
            provisional_text: String::new(),
            provisional_sequence: 0,
            stream_task: None,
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
            undo_generation: 0,
            undo_task: None,
            undo_button_focus,
            undo_confirm_focus: cx.focus_handle().tab_stop(true),
            undo_cancel_focus: cx.focus_handle().tab_stop(true),
        };
        view.list.set_follow_mode(FollowMode::Tail);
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
        self.loading = false;
        self.error =
            (!selection_matches).then_some("Selected seat data does not match this transcript.");
        self.first_page_loaded = false;
        self.provisional_text.clear();
        self.provisional_sequence = 0;
        self.stream_task = None;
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

    pub(crate) fn attach_started_run(&mut self, started: StartedRun, cx: &mut Context<Self>) {
        if started.project != self.target.project || started.owner != self.target.seat {
            return;
        }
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
        self.next_cursor = None;
        self.list.reset(0);
        self.loading = false;
        self.error = None;
        self.first_page_loaded = false;
        self.provisional_text.clear();
        self.provisional_sequence = 0;
        self.load_next_page(cx);

        let target = self.target;
        let run = started.run;
        let attempt = started.attempt;
        let mut provisional = started.provisional;
        let mut completion = started.completion;
        self.stream_task = Some(cx.spawn(async move |this, cx| loop {
            tokio::select! {
                event = provisional.recv() => match event {
                    Ok(event) if event.run == run && event.attempt == attempt => {
                        let _ = this.update(cx, |this, cx| {
                            if this.target != target || this.run != Some(run) || event.sequence <= this.provisional_sequence {
                                return;
                            }
                            this.provisional_sequence = event.sequence;
                            this.provisional_text.push_str(&event.text);
                            cx.notify();
                        });
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let _ = this.update(cx, |this, cx| {
                            if this.target != target || this.run != Some(run) {
                                return;
                            }
                            this.provisional_text.clear();
                            this.blocks.clear();
                            this.next_cursor = None;
                            this.first_page_loaded = false;
                            this.loading = false;
                            this.list.reset(0);
                            this.load_next_page(cx);
                        });
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                result = &mut completion => {
                    let _result: Result<Result<CommandReceipt, RuntimeError>, _> = result;
                    let _ = this.update(cx, |this, cx| {
                        if this.target != target || this.run != Some(run) {
                            return;
                        }
                        this.provisional_text.clear();
                        this.blocks.clear();
                        this.next_cursor = None;
                        this.first_page_loaded = false;
                        this.loading = false;
                        this.list.reset(0);
                        this.load_next_page(cx);
                    });
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn load_next_page(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let Some(run) = self.run else {
            if !self.history_lookup_allowed {
                self.loading = false;
                return;
            }
            let target = self.target;
            let request_generation = self.request_generation;
            let seat = target.seat;
            let data = self.data.clone();
            self.loading = true;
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
                    this.loading = false;
                    match result {
                        Ok(Some((run, page))) => {
                            this.run = Some(run);
                            this.accept_page(page);
                        }
                        Ok(None) => this.first_page_loaded = true,
                        Err(error) => this.error = Some(transcript_error_copy(&error)),
                    }
                    cx.notify();
                });
            }));
            cx.notify();
            return;
        };
        if self.first_page_loaded && self.next_cursor.is_none() {
            return;
        }

        let cursor = self.next_cursor;
        let target = self.target;
        let request_generation = self.request_generation;
        let data = self.data.clone();
        self.loading = true;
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
                this.loading = false;
                match result {
                    Ok(page) => this.accept_page(page),
                    Err(error) => this.error = Some(transcript_error_copy(&error)),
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
        self.next_cursor = None;
        self.list.reset(0);
        self.loading = false;
        self.error = None;
        self.first_page_loaded = false;
        self.load_next_page(cx);
        cx.notify();
    }

    fn accept_page(&mut self, page: TranscriptContentPage) {
        if page.project != self.target.project || Some(page.run) != self.run {
            self.error = Some("This transcript page no longer matches the selected seat.");
            return;
        }
        let start = self.blocks.len();
        let count = page.blocks.len();
        self.blocks.extend(page.blocks);
        if count > 0 {
            self.list.splice(start..start, count);
        }
        self.next_cursor = page.next_cursor;
        self.first_page_loaded = true;
    }

    fn follow_latest(&mut self, cx: &mut Context<Self>) {
        self.list.scroll_to_end();
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    fn page_label(&self) -> Option<String> {
        if !self.first_page_loaded {
            if self.run.is_none() && !self.loading {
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

    fn render_toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        if self.page_label().is_none()
            && (self.list.is_following_tail() || self.blocks.is_empty())
            && self.next_cursor.is_none()
            && !self.loading
            && self.error.is_none()
        {
            return div();
        }
        let mut toolbar = div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_1());
        if let Some(label) = self.page_label() {
            toolbar = toolbar.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(label),
            );
        }

        if !self.list.is_following_tail() && !self.blocks.is_empty() {
            toolbar = toolbar.child(
                Button::new("transcript-follow-latest")
                    .label("Follow latest")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.follow_latest(cx))),
            );
        }

        if self.next_cursor.is_some() && !self.loading {
            toolbar = toolbar.child(
                Button::new("transcript-load-next-page")
                    .label("Load next page")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.load_next_page(cx))),
            );
        } else if self.loading && self.first_page_loaded {
            toolbar = toolbar.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child("Loading next page"),
            );
        }
        if let Some(error) = self.error {
            toolbar = toolbar.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.status_error)
                    .child(error),
            );
            if self.run.is_some() || self.history_lookup_allowed {
                toolbar = toolbar.child(
                    Button::new("transcript-retry-page")
                        .label("Retry")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.load_next_page(cx))),
                );
            }
        }
        toolbar
    }

    fn render_content(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        if self.run.is_none() && self.loading {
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
        if self.blocks.is_empty() && self.loading && self.provisional_text.is_empty() {
            return div()
                .flex_1()
                .p_4()
                .text_color(theme.text_muted)
                .child("Loading transcript entries…");
        }
        if self.blocks.is_empty() && self.provisional_text.is_empty() {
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
            return empty;
        }

        let blocks = self.blocks.clone();
        let provisional_text = self.provisional_text.clone();
        let row_theme = *theme;
        let mut content = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .justify_center()
            .child(
                chat_column().child(
                    list(self.list.clone(), move |index, _, _| {
                        blocks.get(index).map_or_else(
                            || div().into_any(),
                            |block| render_block(block, &row_theme).into_any(),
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
}

impl Render for TranscriptView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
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
            .child(self.render_content(&theme, cx))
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

fn render_block(block: &TranscriptMessageBlock, theme: &Theme) -> gpui::Div {
    let role = role_label(block.message.role());
    let body = message_text(&block.message);
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::SM))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(role),
        )
        .child(
            div()
                .w_full()
                .text_size(px(13.))
                .text_color(theme.text)
                .child(body),
        )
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
    use super::{message_text, role_label, transcript_truncation_notice};
    use hull_core::{ContentBlock, Message, MessageId, Role};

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
    fn transcript_truncation_notice_only_appears_when_more_entries_exist() {
        assert_eq!(transcript_truncation_notice(false), None);
        assert_eq!(
            transcript_truncation_notice(true),
            Some("More transcript entries are available.")
        );
    }
}
