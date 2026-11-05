//! Stable conversation controls and truthful in-flight status.

use gpui::{Context, div, prelude::*, px};
use gpui_component::{
    Selectable, Sizable,
    button::{Button, ButtonVariants},
};

use super::{
    TranscriptPageLoadState, TranscriptView, is_internal_transcript_event, transcript_row_message,
};
use crate::theme::{TRANSCRIPT_STATUS_ROW_HEIGHT, Theme};

impl TranscriptView {
    pub(super) fn render_toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let run_waiting_with_content = self.run_waiting() && !self.rows.is_empty();
        let tool_activity_with_content = self.tool_activity_active()
            && (!self.rows.is_empty() || !self.provisional_text.is_empty());
        let internal_event_count = self
            .rows
            .iter()
            .filter(|row| is_internal_transcript_event(transcript_row_message(row)))
            .count();
        let has_content = internal_event_count > 0
            || self.page_label().is_some()
            || run_waiting_with_content
            || tool_activity_with_content
            || !(self.list.is_following_tail() || self.rows.is_empty())
            || self.current_cursor().is_some()
            || self.current_page_state().is_loading()
            || self.error.is_some();
        if self.run.is_none() && !has_content {
            return div();
        }
        // Keep the conversation at the same vertical position when work ends.
        // The empty row contains neither a mark nor a misleading status label.
        let mut toolbar = div()
            .w_full()
            .h(px(TRANSCRIPT_STATUS_ROW_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .when(has_content, |row| {
                row.border_b_1().border_color(theme.border)
            })
            .child(div().flex_1());
        toolbar = Self::append_activity_statuses(
            toolbar,
            theme,
            run_waiting_with_content,
            tool_activity_with_content,
        );
        if let Some(label) = self.page_label() {
            toolbar = toolbar.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(label),
            );
        }
        self.append_toolbar_controls(toolbar, theme, cx)
    }

    fn append_activity_statuses(
        mut toolbar: gpui::Div,
        theme: &Theme,
        run_waiting: bool,
        tool_activity: bool,
    ) -> gpui::Div {
        for (visible, id, label) in [
            (run_waiting, "transcript-run-waiting-status", "Working"),
            (
                tool_activity,
                "transcript-tool-activity-status",
                "Using a tool",
            ),
        ] {
            if visible {
                toolbar = toolbar.child(
                    div()
                        .id(id)
                        .role(gpui::Role::Status)
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::spacing::ICON_GAP))
                        .text_size(px(12.))
                        .text_color(theme.text_muted)
                        .child(crate::waiting_mark::waiting_mark(
                            crate::theme::WAITING_MARK_INLINE_SIZE,
                            theme,
                            true,
                        ))
                        .child(label),
                );
            }
        }
        toolbar
    }

    fn append_toolbar_controls(
        &self,
        mut toolbar: gpui::Div,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let internal_event_count = self
            .rows
            .iter()
            .filter(|row| is_internal_transcript_event(transcript_row_message(row)))
            .count();
        if internal_event_count > 0 {
            toolbar = toolbar.child(
                Button::new("transcript-toggle-internal-events")
                    .label(if self.internal_event_visibility.is_visible() {
                        "System/hook events".to_owned()
                    } else {
                        format!("System/hook events ({internal_event_count})")
                    })
                    .accessibility_label(format!(
                        "{} system and hook events",
                        if self.internal_event_visibility.is_visible() {
                            "Hide"
                        } else {
                            "Show"
                        }
                    ))
                    .small()
                    .ghost()
                    .selected(self.internal_event_visibility.is_visible())
                    .tooltip(if self.internal_event_visibility.is_visible() {
                        "Hide system and hook events"
                    } else {
                        "Show system and hook events"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.internal_event_visibility.toggle();
                        cx.notify();
                    })),
            );
        }
        if !self.list.is_following_tail() && !self.rows.is_empty() {
            toolbar = toolbar.child(
                Button::new("transcript-follow-latest")
                    .label("Follow latest")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.follow_latest(cx))),
            );
        }
        if self.current_cursor().is_some() && !self.current_page_state().is_loading() {
            toolbar = toolbar.child(
                Button::new("transcript-load-next-page")
                    .label("Load next page")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.load_next_page(cx))),
            );
        } else if self.current_page_state() == TranscriptPageLoadState::LoadingNextPage {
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
                        .on_click(cx.listener(|this, _, _, cx| this.retry_load(cx))),
                );
            }
        }
        toolbar
    }
}
