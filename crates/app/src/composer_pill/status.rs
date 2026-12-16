use super::*;
use crate::hull_spinner::HULL_SPINNER_INLINE_SIZE;
use crate::hull_spinner::hull_spinner;
use crate::theme::{CONTROL_RADIUS, META_SIZE, spacing};
use crate::toast_stack::{Notice, ToastWindowExt as _};
use gpui::AnyElement;
use gpui_component::{Disableable, Sizable};

struct ComposerToast;

fn toast_keys(composer: gpui::EntityId) -> [(&'static str, gpui::EntityId); 2] {
    [("composer-error", composer), ("composer-notice", composer)]
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct ComposerMessage {
    text: String,
    error: bool,
    action: Option<&'static str>,
}

/// A composer message for a parent that shows its own, rather than toasts.
pub(crate) struct InlineMessage {
    pub text: String,
    pub error: bool,
    pub dismissable: bool,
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

/// `catalog_window` is the selected model's limit, shown while no response has reported usage.
pub(super) fn context_usage_presentation(
    state: hull_runtime::ContextUsageState,
    catalog_window: Option<u32>,
) -> ContextUsagePresentation {
    let count = crate::format::grouped_count;
    let window_line = |window: Option<u32>| {
        window.map(|window| format!("Window: {} tokens", count(u64::from(window))))
    };
    let unknown = |lines: [Option<String>; 3]| ContextUsagePresentation {
        percent: None,
        tooltip: lines.into_iter().flatten().collect::<Vec<_>>().join("\n"),
    };
    let hull_runtime::ContextUsageState::Reported(snapshot) = state else {
        return unknown([
            Some("Context usage unknown".to_owned()),
            Some("Shown after the next response that reports it.".to_owned()),
            window_line(catalog_window),
        ]);
    };
    let tokens = snapshot.tokens;
    let window = snapshot.context_window_tokens.filter(|window| *window > 0);
    let used = tokens
        .cache_read
        .zip(tokens.cache_write)
        .and_then(|(read, write)| tokens.input.checked_add(read)?.checked_add(write));
    let Some(used) = used else {
        return unknown([
            Some("Context usage unknown".to_owned()),
            Some(format!(
                "{} uncached input tokens reported; cached input unknown.",
                count(tokens.input)
            )),
            window_line(window),
        ]);
    };
    let cache_hits = tokens.cache_read.filter(|read| *read > 0).map(|read| {
        format!(
            "Cache hit rate {}%",
            u128::from(read) * 100 / u128::from(used)
        )
    });
    let Some(window) = window.map(u64::from) else {
        return unknown([
            Some(format!("{} tokens used", count(used))),
            Some("The model’s context window is unknown.".to_owned()),
            cache_hits,
        ]);
    };
    let percent = (u128::from(used) * 100 / u128::from(window)).min(100) as u8;
    let detail = match percent {
        80.. => "Compact soon to keep room for replies".to_owned(),
        _ if used == 0 => "Reported by the latest response".to_owned(),
        _ => format!("Latest response · {} remaining", count(window - used)),
    };
    let usage = format!(
        "{} of {} tokens used ({percent}%)",
        count(used),
        count(window)
    );
    let lines = [Some(usage), Some(detail), cache_hits];
    ContextUsagePresentation {
        percent: Some(percent),
        ..unknown(lines)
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

    /// What the composer owes the user, as toasts above it: a failure, then a notice.
    /// A failure with an action is not tied to a timer: it stays until it is resolved.
    fn messages(&self, cx: &App) -> [Option<ComposerMessage>; 2] {
        if self.status.initial_history_pending {
            return [None, None];
        }
        let dictation = self.dictation.as_ref().map(|dictation| dictation.read(cx));
        let error = self
            .status
            .error
            .clone()
            .or_else(|| dictation?.message().map(str::to_owned))
            .map(|text| ComposerMessage {
                text,
                error: true,
                action: self.status.error_action,
            });
        let notice = self
            .status
            .notice
            .clone()
            .or_else(|| dictation?.notice().map(str::to_owned))
            .or_else(|| {
                matches!(
                    self.voice_state(cx),
                    VoiceControlState::Draft | VoiceControlState::DraftEdited
                )
                .then(|| dictation?.status_line(cx))
                .flatten()
            })
            .map(|text| ComposerMessage {
                text,
                error: false,
                action: None,
            });
        [error, notice]
    }

    /// The failure, then the notice, a parent with `inline_messages` shows below the composer.
    pub(crate) fn inline_messages(&self, cx: &App) -> Vec<InlineMessage> {
        let dictation = self.dictation.as_ref().map(|dictation| dictation.read(cx));
        let [error, notice] = self.messages(cx);
        let error = error.map(|message| InlineMessage {
            text: message.text,
            error: true,
            dismissable: true,
        });
        let notice = notice.map(|message| InlineMessage {
            text: message.text,
            error: false,
            // A draft's status line is not a dismissable message.
            dismissable: self.status.notice.is_none()
                && dictation.is_some_and(|dictation| dictation.notice().is_some()),
        });
        error.into_iter().chain(notice).collect()
    }

    /// Dismisses the dictation failure or notice a parent shows inline.
    pub(crate) fn dismiss_dictation_message(&mut self, error: bool, cx: &mut Context<Self>) {
        if let Some(dictation) = &self.dictation {
            dictation.update(cx, |dictation, cx| {
                if error {
                    dictation.clear_message(cx);
                } else {
                    dictation.clear_notice(cx);
                }
            });
        }
    }

    fn emit_error_action(&self, cx: &mut Context<Self>) {
        cx.emit(
            self.status
                .error_action_identity
                .clone()
                .map_or(ComposerEvent::Retry, ComposerEvent::ErrorAction),
        );
    }

    /// Called from render: the toasts follow the messages, and a message already shown is not shown again.
    pub(super) fn sync_message_toasts(&mut self, window: &Window, cx: &mut Context<Self>) {
        let next = if self.status.inline_messages {
            [None, None]
        } else {
            self.messages(cx)
        };
        if next == self.message_toasts {
            return;
        }
        if self.toast_window.is_none() {
            let handle = window.window_handle();
            self.toast_window = Some(handle);
            let entity = cx.entity_id();
            cx.on_release(move |_, cx| {
                cx.defer(move |cx| {
                    // The window may be gone with the composer.
                    drop(handle.update(cx, |_, window, cx| {
                        for key in toast_keys(entity) {
                            window.remove_toast1::<ComposerToast>(key, cx);
                        }
                    }));
                });
            })
            .detach();
        }
        self.message_toasts = next.clone();
        cx.defer_in(window, move |this, window, cx| {
            if this.message_toasts != next {
                return;
            }
            for (key, message) in toast_keys(cx.entity_id()).into_iter().zip(next) {
                let Some(message) = message else {
                    window.remove_toast1::<ComposerToast>(key, cx);
                    continue;
                };
                let notice = if message.error {
                    Notice::error()
                } else {
                    Notice::default()
                };
                let mut notice = notice.id1::<ComposerToast>(key).message(message.text);
                if let Some(label) = message.action {
                    let weak = cx.weak_entity();
                    notice = notice.sticky().action(move |_, _| {
                        let weak = weak.clone();
                        crate::components::toast_retry("composer-message-action")
                            .label(label)
                            .on_click(move |_, _, cx| {
                                // The composer can close while its toast is still up.
                                drop(weak.update(cx, |this, cx| this.emit_error_action(cx)));
                            })
                    });
                } else if message.error {
                    notice = notice.sticky().with_dismiss("composer-message-dismiss");
                }
                window.push_toast(notice, cx);
            }
        });
    }

    /// The seat is no longer showing: take the toasts down and put them back when the composer is shown again.
    pub(crate) fn clear_message_toasts(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.toast_window else {
            return;
        };
        if self.message_toasts.iter().all(Option::is_none) {
            return;
        }
        self.message_toasts = [None, None];
        let entity = cx.entity_id();
        cx.defer(move |cx| {
            drop(handle.update(cx, |_, window, cx| {
                for key in toast_keys(entity) {
                    window.remove_toast1::<ComposerToast>(key, cx);
                }
            }));
        });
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
                    crate::components::ActionVariant::Default,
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
            let id = format!(
                "{id_prefix}.recovery-action.{:p}",
                Rc::as_ptr(&notice.identity)
            );
            let accessibility_label = if notice.welcome {
                notice.card.0.clone()
            } else {
                notice.actions[0].clone()
            };
            let button = if welcome_card {
                let button = gpui_kit::base::Button::new(id)
                    .track_focus(focus)
                    .accessibility_label(accessibility_label)
                    .tab_stop(true)
                    .on_click(move |event, window, cx| listener(event, window, cx))
                    .rounded(px(CONTROL_RADIUS))
                    .border_1();
                crate::components::welcome_card(
                    button,
                    theme,
                    focus.is_focused(window) && window.last_input_was_keyboard(),
                )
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
                                        .child(notice.card.0.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(META_SIZE))
                                        .line_height(px(spacing::MD))
                                        .text_color(theme.text_muted)
                                        .child(notice.card.1.clone()),
                                ),
                        ),
                )
                .into_any_element()
            } else {
                crate::components::action_button(
                    id,
                    crate::components::ActionVariant::Primary,
                    crate::components::ActionSize::Default,
                )
                .track_focus(focus)
                .accessibility_label(accessibility_label)
                .tab_stop(true)
                .on_click(move |event, window, cx| listener(event, window, cx))
                .text_size(px(META_SIZE))
                .flex_shrink_0()
                .child(notice.action_label.clone())
                .into_any_element()
            };
            Some(button)
        } else {
            None
        }
    }
}
