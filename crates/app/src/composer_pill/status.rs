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
    /// Only a failure can be dismissed.
    pub error: bool,
}

#[cfg(test)]
mod context_usage_tests;

pub(super) fn recovery_action_is_visible(notice: &ComposerRecoveryNotice) -> bool {
    !notice.action_label.trim().is_empty() && (notice.busy || !notice.actions.is_empty())
}

pub(super) struct ContextUsagePresentation {
    pub(super) percent: Option<u8>,
    /// Full wording for the meter's accessible name.
    pub(super) detail: String,
    pub(super) used: Option<String>,
    pub(super) remaining: Option<String>,
    pub(super) window: String,
    pub(super) secondary: String,
    pub(super) warning: Option<String>,
}

/// `catalog_window` is the selected model's limit, shown while no response has reported usage.
pub(super) fn context_usage_presentation(
    usage: crate::transcript::ContextUsage,
    catalog_window: Option<u32>,
) -> ContextUsagePresentation {
    use crate::transcript::ContextUsage;
    let count = crate::format::grouped_count;
    let (snapshot, previous) = match usage {
        ContextUsage::Latest(snapshot) => (snapshot, false),
        ContextUsage::Previous(snapshot) => (snapshot, true),
        ContextUsage::Unknown => {
            let window = catalog_window.filter(|window| *window > 0).map_or_else(
                || "Context window unknown".to_owned(),
                |window| format!("{} token window", count(u64::from(window))),
            );
            return ContextUsagePresentation {
                percent: None,
                detail: format!(
                    "Used: Unknown\nWindow: {}\nAwaiting a reported response",
                    catalog_window.filter(|window| *window > 0).map_or_else(
                        || "Unknown".to_owned(),
                        |window| format!("{} tokens", count(u64::from(window)))
                    )
                ),
                used: None,
                remaining: None,
                window,
                secondary: "Waiting for a reported response".to_owned(),
                warning: None,
            };
        }
    };
    let tokens = snapshot.tokens;
    let used = crate::transcript::context_used_tokens(snapshot);
    let window = snapshot
        .context_window_tokens
        .filter(|window| *window > 0)
        .map(u64::from);
    let percent = used
        .zip(window)
        .map(|(used, window)| (u128::from(used) * 100 / u128::from(window)).min(100) as u8);
    let mut lines = vec![
        format!(
            "Used: {}",
            used.map_or_else(
                || "Unknown".to_owned(),
                |used| format!("{} tokens", count(used))
            )
        ),
        format!(
            "Window: {}",
            window.map_or_else(
                || "Unknown".to_owned(),
                |window| format!("{} tokens", count(window))
            )
        ),
    ];
    let mut secondary = Vec::new();
    let remaining = if let (Some(used), Some(window)) = (used, window) {
        let remaining = window.saturating_sub(used);
        lines.push(format!("Remaining: {} tokens", count(remaining)));
        Some(format!("{} remaining", count(remaining)))
    } else if used.is_none() {
        let uncached = format!(
            "{} uncached input tokens; cached input unknown",
            count(tokens.input)
        );
        lines.push(uncached.clone());
        secondary.push(uncached);
        None
    } else {
        None
    };
    if used.is_some() && (tokens.cache_read.is_none() || tokens.cache_write.is_none()) {
        lines.push("Cache breakdown: Unknown".to_owned());
        secondary.push("Cache breakdown unknown".to_owned());
    }
    if let (Some(used), Some(read)) = (
        used.filter(|used| *used > 0),
        tokens.cache_read.filter(|read| *read > 0),
    ) {
        lines.push(format!(
            "Cache hit rate: {}%",
            u128::from(read) * 100 / u128::from(used)
        ));
        secondary.push(format!(
            "{}% cache hit",
            u128::from(read) * 100 / u128::from(used)
        ));
    }
    let reading = if previous {
        "Previous reading"
    } else {
        "Latest response"
    };
    lines.push(reading.to_owned());
    secondary.insert(0, reading.to_owned());
    let warning = percent
        .filter(|percent| *percent >= 80)
        .map(|_| "Compact soon to keep room for replies".to_owned());
    lines.extend(warning.iter().cloned());
    ContextUsagePresentation {
        percent,
        detail: lines.join("\n"),
        used: used
            .map(|used| format!("{} used", count(used)))
            .or_else(|| window.is_some().then(|| "Usage unknown".to_owned())),
        remaining,
        window: window.map_or_else(
            || "Context window unknown".to_owned(),
            |window| format!("{} token window", count(window)),
        ),
        secondary: secondary.join(" · "),
        warning,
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
        let [error, notice] = self.messages(cx);
        let error = error.map(|message| InlineMessage {
            text: message.text,
            error: true,
        });
        let notice = notice.map(|message| InlineMessage {
            text: message.text,
            error: false,
        });
        error.into_iter().chain(notice).collect()
    }

    /// Dismisses the dictation failure a parent shows inline.
    pub(crate) fn dismiss_dictation_failure(&mut self, cx: &mut Context<Self>) {
        if let Some(dictation) = &self.dictation {
            dictation.update(cx, |dictation, cx| dictation.clear_message(cx));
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
