//! Stable conversation controls and truthful in-flight status.

use crate::theme::ActiveHullTheme as _;
use gpui::{Context, div, prelude::*, px};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};

use super::{TranscriptPageLoadState, TranscriptView};
const TRANSCRIPT_STATUS_ROW_HEIGHT: f32 = 36.0;

impl TranscriptView {
    pub(super) fn render_toolbar(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let has_content = self.page_label().is_some()
            || !(self.list.is_following_tail() || self.rows.is_empty())
            || self.current_cursor().is_some()
            || self.current_page_state().is_loading()
            || self.error.is_some();
        if !has_content {
            return div();
        }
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
        if let Some(label) = self.page_label() {
            toolbar = toolbar.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(label),
            );
        }
        self.append_toolbar_controls(toolbar, cx)
    }

    fn append_toolbar_controls(&self, mut toolbar: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        if !self.list.is_following_tail() && !self.rows.is_empty() {
            toolbar = toolbar.child(
                Button::new("transcript-follow-latest")
                    .label("Follow latest")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.follow_latest(cx))),
            );
        }
        if self.current_cursor().is_some()
            && !self.current_page_state().is_loading()
            && self.error.is_none()
        {
            let (id, label) = if self.fragment_progress().is_some() {
                ("transcript-load-next-fragment", "Load next chunk")
            } else {
                ("transcript-load-next-page", "Load next page")
            };
            toolbar = toolbar.child(
                Button::new(id)
                    .debug_selector(move || id.to_owned())
                    .label(label)
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.load_next_page(cx))),
            );
        } else if self.current_page_state() == TranscriptPageLoadState::LoadingNextPage {
            let label = if self.fragment_progress().is_some() {
                "Loading next chunk"
            } else {
                "Loading next page"
            };
            toolbar = toolbar.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(label),
            );
        }
        if let Some(error) = self.error {
            toolbar = toolbar.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.status_error)
                    .child(error),
            );
            toolbar = toolbar.child(
                Button::new("transcript-retry-page")
                    .label("Retry")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.retry_load(cx))),
            );
        }
        toolbar
    }
}
