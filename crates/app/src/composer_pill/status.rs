use std::{sync::Arc, time::Duration};

use super::*;
use crate::hull_spinner::hull_spinner;
use crate::theme::{
    CONTROL_HEIGHT_SM, CONTROL_RADIUS, HULL_SPINNER_INLINE_SIZE, META_SIZE, spacing,
};
use gpui::{Animation, AnimationExt as _, AnyElement, FontFeatures};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    menu::{PopupMenu, PopupMenuItem},
    popover::Popover,
};
use gpui_kit::TestSupportExt;

fn recovery_popup(
    items: Vec<(String, Listener)>,
    trigger_focus: FocusHandle,
    window: &mut Window,
    cx: &mut Context<gpui_component::popover::PopoverState>,
) -> Entity<PopupMenu> {
    let menu = PopupMenu::build(window, cx, move |menu, _, _| {
        items.iter().fold(menu, |menu, (label, listener)| {
            let listener = listener.clone();
            menu.item(
                PopupMenuItem::new(label.clone())
                    .on_click(move |event, window, cx| listener(event, window, cx)),
            )
        })
    });
    let menu_focus = menu.clone();
    window.on_next_frame(move |window, cx| menu_focus.focus_handle(cx).focus(window, cx));
    let popover = cx.entity().downgrade();
    window
        .subscribe(&menu, cx, move |_, _: &gpui::DismissEvent, window, cx| {
            trigger_focus.focus(window, cx);
            if let Some(popover) = popover.upgrade() {
                popover.update(cx, |state, cx| state.dismiss(window, cx));
            }
        })
        .detach();
    menu
}

#[cfg(test)]
mod context_usage_tests;

pub(super) fn recovery_action_is_visible(notice: &ComposerRecoveryNotice) -> bool {
    !notice.action_label.trim().is_empty() && (notice.busy || !notice.actions.is_empty())
}

pub(super) struct ContextUsagePresentation {
    pub(super) percent: Option<u8>,
    pub(super) tooltip: String,
}

pub(super) fn context_usage_presentation(
    state: hull_runtime::ContextUsageState,
) -> ContextUsagePresentation {
    let hull_runtime::ContextUsageState::Reported(snapshot) = state else {
        return ContextUsagePresentation {
            percent: None,
            tooltip: "Latest response usage unknown · remaining tokens unknown · cache hit rate unknown · context window unknown".to_owned(),
        };
    };
    let tokens = snapshot.tokens;
    let prompt_tokens = match (tokens.cache_read, tokens.cache_write) {
        (Some(cache_read), Some(cache_write)) => tokens
            .input
            .checked_add(cache_read)
            .and_then(|prompt| prompt.checked_add(cache_write)),
        _ => None,
    };
    let percent = prompt_tokens
        .zip(snapshot.context_window_tokens)
        .and_then(|(used, capacity)| {
            if capacity == 0 {
                return None;
            }
            u8::try_from((u128::from(used) * 100 / u128::from(capacity)).min(100)).ok()
        });
    let cache_hit_percent =
        prompt_tokens
            .zip(tokens.cache_read)
            .and_then(|(prompt, cache_read)| {
                if prompt == 0 {
                    return None;
                }
                u8::try_from(u128::from(cache_read) * 100 / u128::from(prompt)).ok()
            });
    let usage = prompt_tokens.map_or_else(
        || {
            format!(
                "total usage unknown; uncached input {} tokens",
                tokens.input
            )
        },
        |used| format!("usage {used} tokens"),
    );
    let remaining = prompt_tokens
        .zip(snapshot.context_window_tokens)
        .map_or_else(
            || "unknown".to_owned(),
            |(used, capacity)| format!("{} tokens", u64::from(capacity).saturating_sub(used)),
        );
    let cache_hit =
        cache_hit_percent.map_or_else(|| "unknown".to_owned(), |value| format!("{value}%"));
    let context_window = snapshot
        .context_window_tokens
        .map_or_else(|| "unknown".to_owned(), |value| format!("{value} tokens"));
    ContextUsagePresentation {
        percent,
        tooltip: format!(
            "Latest response · {usage} · remaining tokens {remaining} · cache hit rate {cache_hit} · context window {context_window}"
        ),
    }
}

fn recording_status_dot(reduce_motion: bool, cx: &App) -> AnyElement {
    let theme = cx.hull_theme();
    let dot = div()
        .size(px(crate::theme::STATUS_DOT_SIZE))
        .rounded_full()
        .bg(theme.status_error);
    if reduce_motion || theme.increase_contrast {
        dot.into_any_element()
    } else {
        dot.with_animation(
            "new-work-recording-status-pulse",
            Animation::new(Duration::from_millis(1200)).repeat(),
            |element, phase| {
                let opacity = 0.55 + 0.45 * (1.0 - (std::f32::consts::TAU * phase).cos()) / 2.0;
                element.opacity(opacity)
            },
        )
        .into_any_element()
    }
}

impl Composer {
    pub(super) fn progress_indicator(progress: String, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.hull_theme();
        div()
            .id("composer-progress-status")
            .role(gpui::Role::Status)
            .flex()
            .items_center()
            .gap(px(spacing::ICON_GAP))
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(hull_spinner(HULL_SPINNER_INLINE_SIZE, true, cx))
            .child(progress)
    }

    pub(super) fn error_view(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = cx.hull_theme();
        let error = self.status.error.clone().or_else(|| {
            self.dictation
                .as_ref()
                .and_then(|dictation| dictation.read(cx).message().map(str::to_owned))
        })?;
        let id_prefix = self.config.id_prefix;
        let retry_id = format!("{id_prefix}.retry");
        let retry = self
            .status
            .error_action
            .or_else(|| self.config.retry_button.then_some("Retry"))
            .map(|label| (label, Self::emit(cx, ComposerEvent::Retry)));
        Some(
            div()
                .id(format!("{id_prefix}.error"))
                .role(gpui::Role::Status)
                .aria_label(error.clone())
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .text_color(theme.status_error)
                .child(error)
                .when_some(retry, |this, (label, handler)| {
                    this.child(
                        Button::new(retry_id.clone())
                            .accessibility_id(retry_id)
                            .debug_selector(|| "composer-retry".to_owned())
                            .label(label)
                            .small()
                            .ghost()
                            .rounded(px(CONTROL_RADIUS))
                            .text_color(theme.text_muted)
                            .on_click(move |event, window, cx| handler(event, window, cx)),
                    )
                })
                .test_support(),
        )
    }

    fn model_status_message(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.hull_theme();
        let status = &self.status;
        let reserve = self.config.reserve_model_status_line;
        if !(reserve || status.model_status.is_some()) {
            return None;
        }
        let unavailable = status.model_chip_state == ModelChipState::Unavailable;
        let mut row = div()
            .id(format!("{}.model-status", self.config.id_prefix))
            .debug_selector(|| "model-status-row".to_owned())
            .w_full()
            .min_h(px(CONTROL_HEIGHT_SM))
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(spacing::XS));
        row = if let Some(text) = status.model_status.clone() {
            row.child(
                div()
                    .id(format!("{}.model-status-text", self.config.id_prefix))
                    .role(gpui::Role::Status)
                    .flex_1()
                    .min_w_0()
                    .text_size(px(META_SIZE))
                    .text_color(if unavailable && !status.model_status_quiet {
                        theme.status_waiting
                    } else {
                        theme.text_muted
                    })
                    .line_clamp(2)
                    .child(text),
            )
        } else {
            row.child(div().flex_1().min_w_0())
        };
        if unavailable
            && !reserve
            && let Some(sign_in) = self.provider_settings_control(window, false, cx)
        {
            row = row.child(sign_in);
        }
        Some(row.into_any_element())
    }

    fn voice_status_messages(&self, reduce_motion: bool, cx: &App) -> Vec<AnyElement> {
        let theme = cx.hull_theme();
        let id_prefix = self.config.id_prefix;
        let new_work = self.is_new_work();
        let status_row = |id: String| {
            div()
                .id(id)
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .role(gpui::Role::Status)
        };
        let label = |text: String| {
            div()
                .min_w_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
                .child(text)
        };
        let Some(text) = self
            .dictation
            .as_ref()
            .and_then(|dictation| dictation.read(cx).status_line(cx))
        else {
            return Vec::new();
        };
        let recording = self.voice_state(cx) == VoiceControlState::Recording;
        if new_work && recording {
            let row = status_row(format!("{id_prefix}.status-recording"))
                .child(recording_status_dot(reduce_motion, cx))
                .child(label(text));
            vec![row.into_any_element()]
        } else {
            vec![crate::voice_controls::status_line(
                text, id_prefix, !recording, cx,
            )]
        }
    }

    pub(super) fn status_messages(
        &self,
        window: &Window,
        reduce_motion: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.hull_theme();
        let mut messages = self.voice_status_messages(reduce_motion, cx);
        let reserve_model_status = self.config.reserve_model_status_line
            && !(self.is_new_work()
                && self.voice_state(cx).is_busy()
                && self.status.model_status.is_none());
        if self.is_new_work() && self.status.recovery_notice.is_some() {
            if let Some(recovery) = self.recovery_notice_element(cx) {
                messages.push(recovery);
            }
        } else if (reserve_model_status || self.status.model_status.is_some())
            && let Some(model_status) = self.model_status_message(window, cx)
        {
            messages.push(model_status);
        }
        let dictation_notice = self
            .dictation
            .as_ref()
            .and_then(|dictation| dictation.read(cx).notice().map(str::to_owned));
        if let Some(notice) = self.status.notice.clone().or(dictation_notice) {
            let index = messages.len();
            let loading_notice = notice == crate::model_picker::LOADING_MODEL_STATUS;
            messages.push(
                div()
                    .id(format!("{}.status-{index}", self.config.id_prefix))
                    .w_full()
                    .min_w_0()
                    .role(gpui::Role::Status)
                    .aria_label(notice.clone())
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .when(loading_notice, |this| {
                        this.flex()
                            .items_center()
                            .gap(px(spacing::SM))
                            .child(hull_spinner(HULL_SPINNER_INLINE_SIZE, true, cx))
                    })
                    .child(notice)
                    .test_support()
                    .into_any_element(),
            );
        }
        messages
    }

    fn recovery_action(
        &self,
        notice: &ComposerRecoveryNotice,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.hull_theme();
        let id_prefix = self.config.id_prefix;
        let focus = self.focus.recovery_actions.first();
        if !recovery_action_is_visible(notice) {
            None
        } else if notice.busy {
            Some(
                div()
                    .flex_shrink_0()
                    .text_color(theme.text_muted)
                    .child(notice.action_label.clone())
                    .into_any_element(),
            )
        } else if let (Some(focus), [_]) = (focus, notice.actions.as_slice()) {
            let listener = Self::emit(cx, ComposerEvent::RecoveryAction(0));
            Some(
                gpui_kit::base::Button::new(format!("{id_prefix}.recovery-action"))
                    .track_focus(focus)
                    .accessibility_label(notice.actions[0].clone())
                    .tab_stop(true)
                    .on_click(move |event, window, cx| listener(event, window, cx))
                    .px(px(spacing::SM))
                    .py(px(spacing::XS))
                    .rounded(px(CONTROL_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_size(px(META_SIZE))
                    .text_color(theme.text)
                    .flex_shrink_0()
                    .focus_visible(|style| style.border_2().border_color(theme.focus))
                    .active(|style| style.bg(theme.selected))
                    .hover(|style| style.bg(theme.hover))
                    .child(notice.action_label.clone())
                    .into_any_element(),
            )
        } else if let Some(focus) = focus {
            self.recovery_action_menu(notice, focus, cx)
        } else {
            None
        }
    }

    fn recovery_menu_button(
        &self,
        notice: &ComposerRecoveryNotice,
        focus: &FocusHandle,
        cx: &App,
    ) -> gpui_kit::base::Button {
        let theme = cx.hull_theme();
        gpui_kit::base::Button::new(format!("{}.recovery-action-menu", self.config.id_prefix))
            .accessibility_label(notice.action_label.clone())
            .track_focus(focus)
            .tab_stop(true)
            .px(px(spacing::SM))
            .py(px(spacing::XS))
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .text_size(px(META_SIZE))
            .text_color(theme.text)
            .hover(|style| style.bg(theme.hover))
            .active(|style| style.bg(theme.selected))
            .focus_visible(|style| style.border_2().border_color(theme.focus))
            .child(notice.action_label.clone())
    }

    fn recovery_action_menu(
        &self,
        notice: &ComposerRecoveryNotice,
        focus: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id_prefix = self.config.id_prefix;
        let items: Vec<_> = notice
            .actions
            .iter()
            .enumerate()
            .map(|(index, label)| {
                (
                    label.clone(),
                    Self::emit(cx, ComposerEvent::RecoveryAction(index)),
                )
            })
            .collect();
        let button = self.recovery_menu_button(notice, focus, cx);
        let content_menu = self.recovery_menu.clone();
        let open_menu = self.recovery_menu.clone();
        let weak = cx.weak_entity();
        let trigger_focus = focus.clone();
        Some(
            Popover::new(format!("{id_prefix}.recovery-popover"))
                .appearance(false)
                .overlay_closable(false)
                .trigger(button)
                .open(self.recovery_menu_open)
                .content(move |_, window, cx| {
                    if let Some(menu) = content_menu.borrow().clone() {
                        return menu;
                    }
                    let menu = recovery_popup(items.clone(), trigger_focus.clone(), window, cx);
                    *content_menu.borrow_mut() = Some(menu.clone());
                    menu
                })
                .on_open_change(move |open, _, cx| {
                    if !open {
                        *open_menu.borrow_mut() = None;
                    }
                    drop(weak.update(cx, |this, cx| {
                        this.recovery_menu_open = *open;
                        cx.notify();
                    }));
                })
                .into_any_element(),
        )
    }

    pub(super) fn recovery_notice_element(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.hull_theme();
        let notice = self.status.recovery_notice.clone()?;
        let action = self.recovery_action(&notice, cx);
        let id_prefix = self.config.id_prefix;
        Some(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(spacing::SM))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .children(action)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .text_ellipsis()
                        .id(format!("{id_prefix}.recovery-status"))
                        .role(gpui::Role::Status)
                        .aria_label(notice.message.clone())
                        .text_color(theme.status_waiting)
                        .child(notice.message)
                        .test_support(),
                )
                .into_any_element(),
        )
    }
}
