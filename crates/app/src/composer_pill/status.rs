use super::*;
use crate::hull_spinner::HULL_SPINNER_INLINE_SIZE;
use crate::hull_spinner::hull_spinner;
use crate::theme::{CONTROL_HEIGHT_SM, CONTROL_RADIUS, META_SIZE, spacing};
use gpui::AnyElement;
use gpui_component::{Disableable, Sizable};
use gpui_kit::TestSupportExt;

const FAILURE_MESSAGE_MAX_WIDTH: f32 = 480.0;

/// Darkens a fill for hover and pressed without lowering the label contrast the way opacity does.
fn shade(color: gpui::Rgba, factor: f32) -> gpui::Rgba {
    gpui::Rgba {
        r: color.r * factor,
        g: color.g * factor,
        b: color.b * factor,
        a: color.a,
    }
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

impl Composer {
    pub(super) fn inline_recoveries(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let status = &self.status;
        [
            (
                status.attachment_recovery.clone(),
                &self.focus.attachment_recovery,
                "composer-attachment-content-retry",
                "Couldn’t open the file picker.",
                "Retry",
                status.attachment_busy || status.sending,
                ComposerEvent::RetryAttachment as fn(Rc<()>) -> ComposerEvent,
            ),
            (
                status.effort_recovery.clone(),
                &self.focus.effort_recovery,
                "composer-effort-content-retry",
                "Couldn’t save reasoning effort.",
                "Retry saving effort",
                status.effort_saving || status.sending,
                ComposerEvent::RetryEffort as fn(Rc<()>) -> ComposerEvent,
            ),
        ]
        .into_iter()
        .filter_map(|(identity, focus, id, message, label, disabled, action)| {
            let (identity, focus) = (identity?, focus.as_ref()?);
            let retry = crate::components::action_button(
                format!("{id}-{:p}", Rc::as_ptr(&identity)),
                crate::components::ActionVariant::Outline,
                crate::components::ActionSize::Small,
            )
            .accessibility_id(id)
            .label(label)
            .disabled(disabled)
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(action(identity.clone()))));
            let retry = crate::components::inset_focus_control(
                retry,
                focus,
                window,
                cx,
                (crate::theme::CONTROL_RADIUS, true),
            );
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(crate::components::error_message(
                        format!("{id}.message").into(),
                        message.into(),
                        cx,
                    ))
                    .child(retry)
                    .into_any_element(),
            )
        })
        .collect()
    }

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
        let action = self.status.error_action_identity.clone();
        let control_id = match &action {
            Some(super::ComposerErrorAction::SaveDraft(error)) => {
                format!("{retry_id}.save.{:p}", std::sync::Arc::as_ptr(error))
            }
            _ => format!("{retry_id}.{action:?}"),
        };
        let retry = self.status.error_action.map(|label| {
            let event = action.map_or(ComposerEvent::Retry, ComposerEvent::ErrorAction);
            (label, Self::emit(cx, event))
        });
        Some(
            div()
                .id(format!("{id_prefix}.error"))
                .w_full()
                .min_w_0()
                .role(gpui::Role::Status)
                .aria_label(error.clone())
                .flex()
                .flex_col()
                .items_start()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .text_color(theme.status_error)
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .max_w(px(FAILURE_MESSAGE_MAX_WIDTH))
                        .child(error),
                )
                .when_some(retry, |this, (label, handler)| {
                    this.child(
                        crate::components::action_button(
                            control_id,
                            crate::components::ActionVariant::Outline,
                            if self.status.error_action.is_some() {
                                crate::components::ActionSize::Default
                            } else {
                                crate::components::ActionSize::Small
                            },
                        )
                        .accessibility_id(retry_id)
                        .debug_selector(|| "composer-retry".to_owned())
                        .label(label)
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

    fn voice_status_messages(&self, cx: &App) -> Vec<AnyElement> {
        let id_prefix = self.config.id_prefix;
        let Some(text) = self
            .dictation
            .as_ref()
            .and_then(|dictation| dictation.read(cx).status_line(cx))
        else {
            return Vec::new();
        };
        let recording = self.voice_state(cx) == VoiceControlState::Recording;
        vec![crate::voice_controls::status_line(
            text, id_prefix, !recording, cx,
        )]
    }

    pub(super) fn status_messages(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.hull_theme();
        let dictation_notice = self
            .dictation
            .as_ref()
            .and_then(|dictation| dictation.read(cx).notice().map(str::to_owned));
        if let Some(notice) = self.status.notice.clone().or(dictation_notice) {
            return vec![
                div()
                    .id(format!("{}.status", self.config.id_prefix))
                    .w_full()
                    .min_w_0()
                    .role(gpui::Role::Status)
                    .aria_label(notice.clone())
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(notice)
                    .test_support()
                    .into_any_element(),
            ];
        }
        if self.status.error_action.is_some() {
            return Vec::new();
        }
        if let Some(error) = self.error_view(cx) {
            return vec![error.into_any_element()];
        }
        if (self.config.reserve_model_status_line || self.status.model_status.is_some())
            && let Some(model_status) = self.model_status_message(window, cx)
        {
            return vec![model_status];
        }
        self.voice_status_messages(cx).into_iter().take(1).collect()
    }

    pub(super) fn recovery_action(
        &self,
        notice: &ComposerRecoveryNotice,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.hull_theme();
        let id_prefix = self.config.id_prefix;
        let focus = self.focus.recovery_actions.first();
        if !recovery_action_is_visible(notice) {
            None
        } else if notice.busy {
            Some(
                crate::components::action_button(
                    format!("{id_prefix}.recovery-busy"),
                    crate::components::ActionVariant::Outline,
                    crate::components::ActionSize::Small,
                )
                .accessibility_label("Refreshing provider settings")
                .label(notice.action_label.clone())
                .disabled(true)
                .into_any_element(),
            )
        } else if let (Some(focus), [_]) = (focus, notice.actions.as_slice()) {
            let listener = Self::emit(
                cx,
                ComposerEvent::RecoveryAction(0, notice.identity.clone()),
            );
            let welcome_card = notice.inline && notice.welcome && self.status.show_open_folder;
            Some(
                gpui_kit::base::Button::new(format!(
                    "{id_prefix}.recovery-action.{:p}",
                    Rc::as_ptr(&notice.identity)
                ))
                .track_focus(focus)
                .accessibility_label(if notice.welcome {
                    "Connect a provider".to_owned()
                } else {
                    notice.actions[0].clone()
                })
                .tab_stop(true)
                .on_click(move |event, window, cx| listener(event, window, cx))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .when(welcome_card, |button| {
                    let button = crate::components::welcome_card(
                        button,
                        theme,
                        focus.is_focused(window) && window.last_input_was_keyboard(),
                    );
                    button
                        .on_prepaint(gpui_kit::base::Root::observe_actionable_bounds)
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(spacing::COMPACT))
                                .child(
                                    gpui_component::Icon::new(gpui_kit::assets::IconName::Sparkles)
                                        .with_size(px(crate::theme::ICON_SIZE))
                                        .text_color(theme.text_muted),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_start()
                                        .gap(px(spacing::ICON_GAP))
                                        .child(
                                            div()
                                                .line_height(px(spacing::MD))
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .child("Connect a provider"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(META_SIZE))
                                                .line_height(px(spacing::MD))
                                                .text_color(theme.text_muted)
                                                .child("Set up a provider to start chatting."),
                                        ),
                                ),
                        )
                })
                .when(!welcome_card, |button| {
                    button
                        .px(px(spacing::SM))
                        .py(px(spacing::XS))
                        .border_color(theme.accent)
                        .bg(theme.accent)
                        .text_size(px(META_SIZE))
                        .text_color(theme.on_accent)
                        .flex_shrink_0()
                        .focus_visible(|style| style.border_2().border_color(theme.text))
                        .active(|style| style.bg(shade(theme.accent, 0.85)))
                        .hover(|style| style.bg(shade(theme.accent, 0.93)))
                        .child(notice.action_label.clone())
                })
                .when(notice.inline && !welcome_card, |button| {
                    button.h(px(crate::theme::CONTROL_HEIGHT)).py_0()
                })
                .into_any_element(),
            )
        } else {
            None
        }
    }
}
