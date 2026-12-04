//! Stable conversation controls and truthful in-flight status.

use std::sync::Arc;

use crate::theme::{ActiveHullTheme as _, INLINE_ICON_SIZE, META_SIZE};
use gpui::{Context, div, prelude::*, px};
use gpui_component::tooltip::ManagedTooltipExt as _;
use gpui_component::{Icon, IconName, Sizable, tooltip::Tooltip};
use gpui_kit::{TestSupportExt as _, base::Button as BaseButton};

use super::{TranscriptPageLoadState, TranscriptView};
const TRANSCRIPT_STATUS_ROW_HEIGHT: f32 = 36.0;
const FOLLOW_LATEST_WIDTH: f32 = 126.0;

impl TranscriptView {
    pub(crate) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            if !active {
                if let Some(presenter) = &self.skill_install_presenter {
                    presenter.set_available(false);
                }
            } else {
                let window = self.window;
                let weak = cx.weak_entity();
                cx.defer(move |cx| {
                    window
                        .update(cx, |_, window, cx| {
                            weak.update(cx, |view, _| view.sync_skill_install_presenter(window))
                                .ok();
                        })
                        .ok();
                });
            }
            self.sync_error_toast(cx);
        }
    }

    pub(super) fn sync_error_toast(&self, cx: &mut Context<Self>) {
        let window = self.window;
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    weak.update(cx, |view, cx| view.show_error_toast(window, cx))
                        .ok();
                })
                .ok();
        });
    }

    fn show_error_toast(&self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        use crate::toast_stack::ToastWindowExt as _;
        let key = ("transcript-history", cx.entity_id());
        window.remove_toast1::<Self>(key, cx);
        let Some(error) = self.error else { return };
        if !self.active
            || !self.history_lookup_allowed
            || self
                .dismissed_error
                .as_ref()
                .is_some_and(|id| Arc::ptr_eq(id, &self.error_owner))
        {
            return;
        }
        let (target, run, identity) = (self.target, self.run, self.error_owner.clone());
        let dismissed = identity.clone();
        let weak = cx.weak_entity();
        let dismiss = weak.clone();
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id1::<Self>(key)
                .message(error)
                .persistent()
                .with_dismiss("transcript-error-dismiss")
                .on_dismiss(move |_, cx| {
                    dismiss
                        .update(cx, |view, _| {
                            if Arc::ptr_eq(&view.error_owner, &dismissed) {
                                view.dismissed_error = Some(dismissed.clone());
                            }
                        })
                        .ok();
                })
                .action(move |_, _| {
                    let weak = weak.clone();
                    let identity = identity.clone();
                    crate::theme::toast_retry("transcript-retry-page").on_click(
                        move |event, window, cx| {
                            weak.update(cx, |view, cx| {
                                if !view.active
                                    || view.target != target
                                    || view.run != run
                                    || view.error != Some(error)
                                    || !Arc::ptr_eq(&view.error_owner, &identity)
                                {
                                    return;
                                }
                                let keyboard_owned = matches!(event, gpui::ClickEvent::Keyboard(_));
                                view.retry_load(cx);
                                if keyboard_owned && view.error.is_none() {
                                    view.toolbar_focus.focus(window, cx);
                                }
                            })
                            .ok();
                        },
                    )
                }),
            cx,
        );
    }

    pub(super) fn render_toolbar(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let has_content = self.page_label().is_some()
            || self.current_cursor().is_some()
            || self.current_page_state().is_loading()
            || self.error.is_some();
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
            .gap_2()
            .px_4()
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_1());
        if let Some(label) = self.page_label() {
            toolbar = toolbar.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(label),
            );
        }
        self.append_toolbar_controls(toolbar, cx)
    }

    pub(super) fn follow_latest_overlay(
        &self,
        _window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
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
        #[cfg(target_os = "macos")]
        let glass = crate::composer_pill::control_glass::enabled(_window).then(|| {
            crate::composer_pill::control_glass::backplate(
                "transcript-follow-latest-glass".into(),
                crate::theme::LIST_ROW_HEIGHT / 2.,
            )
            .into_any_element()
        });
        #[cfg(not(target_os = "macos"))]
        let glass: Option<gpui::AnyElement> = None;
        let button = BaseButton::new("transcript-follow-latest")
            .track_focus(&self.follow_latest_focus)
            .accessibility_label("Follow latest")
            .managed_tooltip(|window, cx| Tooltip::new("Follow latest").build(window, cx))
            .w(px(FOLLOW_LATEST_WIDTH))
            .h(px(crate::theme::LIST_ROW_HEIGHT))
            .rounded_full()
            .relative()
            .children(glass)
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .shadow(vec![crate::theme::follow_latest_shadow()])
            .text_color(theme.text)
            .hover(|style| style.bg(theme.hover))
            .active(|style| style.bg(theme.selected))
            .focus_visible(|style| {
                let mut shadows = vec![crate::theme::follow_latest_shadow()];
                shadows.extend(crate::theme::outer_focus_shadow(theme.focus, theme.raised));
                style.shadow(shadows)
            })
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::spacing::XS))
                    .child(
                        Icon::new(IconName::ArrowDown)
                            .with_size(px(INLINE_ICON_SIZE))
                            .text_color(theme.accent),
                    )
                    .child(
                        div()
                            .text_size(px(crate::theme::META_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Follow latest"),
                    ),
            );
        Some(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(button)
                .into_any_element(),
        )
    }

    fn append_toolbar_controls(&self, mut toolbar: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        if let Some(cursor) = self.current_cursor()
            && !self.current_page_state().is_loading()
            && self.error.is_none()
        {
            let target = self.target;
            let host = self.data.clone();
            let (id, label) = if self.fragment_progress().is_some() {
                ("transcript-load-next-fragment", "Load next chunk")
            } else {
                ("transcript-load-next-page", "Load next page")
            };
            toolbar = toolbar.child(
                crate::components::action_button(
                    id,
                    crate::components::ActionVariant::Ghost,
                    crate::components::ActionSize::Small,
                )
                .debug_selector(move || id.to_owned())
                .label(label)
                .on_click(cx.listener(move |this, event, window, cx| {
                    if this.target != target
                        || !this.data.same_host(&host)
                        || this.current_cursor() != Some(cursor)
                        || this.error.is_some()
                        || this.current_page_state().is_loading()
                    {
                        return;
                    }
                    let keyboard_owned = matches!(event, gpui::ClickEvent::Keyboard(_))
                        && this.toolbar_focus.contains_focused(window, cx);
                    this.load_next_page(cx);
                    if keyboard_owned
                        && this.current_page_state() == TranscriptPageLoadState::LoadingNextPage
                    {
                        this.toolbar_focus.focus(window, cx);
                    }
                })),
            );
        } else if self.current_page_state() == TranscriptPageLoadState::LoadingNextPage {
            let label = if self.fragment_progress().is_some() {
                "Loading next chunk"
            } else {
                "Loading next page"
            };
            toolbar = toolbar.child(
                crate::components::loading_status("transcript-continuation-loading", label, cx)
                    .test_support(),
            );
        }
        toolbar
    }
}
