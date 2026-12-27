//! Stable conversation controls and truthful in-flight status.

use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{Context, div, prelude::*, px};
use gpui_component::{FocusableExt as _, Icon, IconName};

use super::TranscriptView;
use crate::toast_stack::{Failure, Notice, Retry, defer_toast, sync_error_toast};
const TRANSCRIPT_STATUS_ROW_HEIGHT: f32 = 36.0;
const FOLLOW_LATEST_WIDTH: f32 = 126.0;

impl TranscriptView {
    pub(crate) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            self.sync_error_toast(cx);
        }
    }

    pub(super) fn sync_error_toast(&self, cx: &mut Context<Self>) {
        defer_toast(self.window, cx, |view, window, cx| {
            view.show_error_toast(window, cx)
        });
    }

    fn show_error_toast(&self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let (target, run, error) = (self.target, self.run, self.error);
        sync_error_toast(
            window,
            cx,
            Notice::error()
                .id1::<Self>(("transcript-history", cx.entity_id()))
                .message(error.unwrap_or_default())
                .with_dismiss("transcript-error-dismiss"),
            self.current_error()
                .filter(|_| self.active && self.history_lookup_allowed)
                .cloned(),
            |view, _| view.current_error().cloned(),
            Some(Retry::new(
                || crate::components::toast_retry("transcript-retry-page"),
                move |view: &mut Self, event, window, cx| {
                    if !view.active
                        || view.target != target
                        || view.run != run
                        || view.error != error
                    {
                        return;
                    }
                    let keyboard_owned = matches!(event, gpui::ClickEvent::Keyboard(_));
                    view.retry_load(cx);
                    if keyboard_owned && view.error.is_none() {
                        view.toolbar_focus.focus(window, cx);
                    }
                },
            )),
        );
    }

    fn current_error(&self) -> Option<&Failure> {
        self.error.map(|_| &self.error_owner)
    }

    pub(super) fn render_toolbar(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let has_content = self.page_label().is_some() || self.error.is_some();
        let toolbar = div().track_focus(&self.toolbar_focus).tab_stop(false);
        if !has_content {
            return toolbar;
        }
        let mut toolbar = toolbar
            .w_full()
            .h(px(TRANSCRIPT_STATUS_ROW_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            // Centred, so it never sits under the Hull chat's floating actions or Back.
            .justify_center()
            .gap_2()
            .px_4()
            .border_b_1()
            .border_color(theme.border);
        if let Some(label) = self.page_label() {
            toolbar = toolbar.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(label),
            );
        }
        toolbar
    }

    pub(super) fn follow_latest_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.list.is_following_tail()
            || self.rows.is_empty()
            || -self.list.scroll_px_offset_for_scrollbar().y
                >= self.list.max_offset_for_scrollbar().y
        {
            return None;
        }
        let theme = cx.hull_theme();
        let target = self.target;
        let run = self.run;
        let selection = self.navigator.selection;
        let button = crate::components::action_button(
            "transcript-follow-latest",
            crate::components::ActionVariant::Default,
            crate::components::ActionSize::Default,
        )
        .track_focus(&self.follow_latest_focus)
        .focus_ring(false)
        .accessibility_label("Follow latest")
        .tooltip("Follow latest")
        .w(px(FOLLOW_LATEST_WIDTH))
        .text_size(px(META_SIZE))
        .font_weight(gpui::FontWeight::MEDIUM)
        .shadow(vec![crate::theme::follow_latest_shadow()]);
        let button = button
            .on_click(cx.listener(move |this, event, window, cx| {
                if this.target == target
                    && this.run == run
                    && this.navigator.selection == selection
                    && !this.rows.is_empty()
                    && !this.list.is_following_tail()
                {
                    let keyboard_owned = matches!(event, gpui::ClickEvent::Keyboard(_))
                        && this.follow_latest_focus.is_focused(window);
                    this.follow_latest(cx);
                    if keyboard_owned {
                        this.reading_focus.focus(window, cx);
                    }
                }
            }))
            .icon(Icon::new(IconName::ArrowDown).text_color(theme.accent))
            .label("Follow latest");
        let mut focus_shadows = vec![crate::theme::follow_latest_shadow()];
        focus_shadows.push(crate::theme::outer_focus_shadow(theme.focus));
        let button = div()
            .track_focus(&self.follow_latest_focus)
            .rounded_full()
            .focus_visible(move |style| style.shadow(focus_shadows))
            .child(button);
        Some(
            div()
                .absolute()
                // Inside the tile, so the pill and its shadow clear a divider below.
                .bottom(px(spacing::MD))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(button)
                .into_any_element(),
        )
    }
}
