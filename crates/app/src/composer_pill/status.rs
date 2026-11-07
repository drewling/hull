use std::{sync::Arc, time::Duration};

use gpui::{
    Animation, AnimationExt as _, ClickEvent, FocusHandle, FontFeatures, Window, div, prelude::*,
    px,
};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};

use super::{ComposerPill, ComposerPillProps, ComposerRecoveryNotice, Listener, ModelChipState};
use crate::theme::{
    CONTROL_HEIGHT_SM, CONTROL_RADIUS, META_SIZE, RECOVERY_NOTICE_MIN_MESSAGE_WIDTH, Theme, spacing,
};
use crate::voice_controls::VoiceControlState;

impl ComposerPill {
    pub(super) fn error_view(
        error: Option<String>,
        retry: Option<Listener>,
        theme: &Theme,
        id_prefix: &str,
    ) -> Option<impl IntoElement> {
        let error = error?;
        let retry_id = format!("{id_prefix}.retry");
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .text_color(theme.status_error)
                .child(error)
                .when_some(retry, |this, handler| {
                    this.child(
                        Button::new(retry_id.clone())
                            .accessibility_id(retry_id)
                            .debug_selector(|| "composer-retry".to_owned())
                            .label("Retry")
                            .small()
                            .ghost()
                            .rounded(px(CONTROL_RADIUS))
                            .text_color(theme.text_muted)
                            .on_click(move |event, window, cx| handler(event, window, cx)),
                    )
                }),
        )
    }

    fn model_status_message(&self, window: &Window, theme: &Theme) -> Option<gpui::AnyElement> {
        if self.props.reserve_model_status_line || self.props.model_status.is_some() {
            let warning = self.props.model_chip_state == ModelChipState::Unavailable;
            let mut row = div()
                .id(format!("{}.model-status", self.props.id_prefix))
                .debug_selector(|| "model-status-row".to_owned())
                .w_full()
                .h(px(CONTROL_HEIGHT_SM))
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(spacing::XS));
            if let Some(status) = self.props.model_status.clone() {
                row = row.child(
                    div()
                        .id(format!("{}.model-status-text", self.props.id_prefix))
                        .role(gpui::Role::Status)
                        .flex_1()
                        .min_w_0()
                        .text_size(px(META_SIZE))
                        .text_color(if warning {
                            theme.status_waiting
                        } else {
                            theme.text_muted
                        })
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(status),
                );
            } else {
                row = row.child(div().flex_1().min_w_0());
            }
            if warning && let Some(handler) = self.handlers.open_provider_settings.clone() {
                let key_handler = handler.clone();
                let focus = &self.props.focus_handles.provider_settings;
                let button_id = format!("{}.provider-sign-in", self.props.id_prefix);
                let button = Button::new(button_id.clone())
                    .accessibility_id(button_id)
                    .debug_selector(|| "model-sign-in-button".to_owned())
                    .accessibility_label("Sign in")
                    .label("Sign in")
                    .small()
                    .ghost()
                    .rounded(px(CONTROL_RADIUS))
                    .h(px(CONTROL_HEIGHT_SM))
                    .px(px(spacing::SM))
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_waiting)
                    .tab_stop(false)
                    .on_click(move |event, window, cx| handler(event, window, cx));
                let sign_in = div()
                    .track_focus(focus)
                    .tab_stop(true)
                    .focus(|style| {
                        style
                            .border_1()
                            .border_color(theme.focus)
                            .rounded(px(CONTROL_RADIUS))
                    })
                    .on_key_down(move |event, window, cx| {
                        if !event.is_held
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            key_handler(&ClickEvent::default(), window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    })
                    .child(crate::theme::focus_ring(button, focus, window, theme));
                row = row.child(sign_in);
            }
            return Some(row.into_any_element());
        }
        None
    }

    fn recording_status_dot(theme: &Theme, reduce_motion: bool) -> gpui::AnyElement {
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

    fn voice_status_messages(&self, theme: &Theme, reduce_motion: bool) -> Vec<gpui::AnyElement> {
        let mut messages = Vec::new();
        if let Some(state) = crate::voice_controls::capture_fixture_state() {
            let mut row = div()
                .id(format!("{}.status-0", self.props.id_prefix))
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .role(gpui::Role::Status)
                .child(crate::voice_controls::simulated_marker(
                    theme,
                    &self.props.id_prefix,
                ));
            if let Some(label) = match state {
                VoiceControlState::Recording => {
                    let elapsed =
                        crate::voice_controls::format_recording_elapsed(Duration::from_secs(
                            crate::voice_controls::capture_fixture_elapsed_seconds(),
                        ));
                    Some(if self.props.send_label == "Send work" {
                        format!("Recording {elapsed} · Stop and insert transcript")
                    } else {
                        format!("Recording {elapsed}")
                    })
                }
                VoiceControlState::Transcribing => Some("Transcribing…".to_owned()),
                _ => None,
            } {
                if state == VoiceControlState::Recording && self.props.send_label == "Send work" {
                    row = row.child(Self::recording_status_dot(theme, reduce_motion));
                }
                row = row.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
                        .child(label),
                );
            }
            messages.push(row.into_any_element());
        } else if let Some(status) = self.voice_status.clone() {
            if self.props.send_label == "Send work"
                && self.rendered_voice_state() == VoiceControlState::Recording
            {
                messages.push(
                    div()
                        .id(format!("{}.status-recording", self.props.id_prefix))
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(spacing::XS))
                        .role(gpui::Role::Status)
                        .child(Self::recording_status_dot(theme, reduce_motion))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
                                .child(if self.props.send_label == "Send work" {
                                    format!("{status} · Stop and insert transcript")
                                } else {
                                    status.to_owned()
                                }),
                        )
                        .into_any_element(),
                );
            } else {
                messages.push(crate::voice_controls::status_line(
                    status,
                    theme,
                    &self.props.id_prefix,
                    self.rendered_voice_state() != VoiceControlState::Recording,
                ));
            }
        }
        messages
    }

    pub(super) fn status_messages(
        &self,
        window: &Window,
        theme: &Theme,
        reduce_motion: bool,
    ) -> Vec<gpui::AnyElement> {
        let mut messages = self.voice_status_messages(theme, reduce_motion);
        let reserve_model_status = self.props.reserve_model_status_line
            && !(self.props.send_label == "Send work"
                && self.rendered_voice_state().is_busy()
                && self.props.model_status.is_none());
        if (reserve_model_status || self.props.model_status.is_some())
            && let Some(model_status) = self.model_status_message(window, theme)
        {
            messages.push(model_status);
        }
        if let Some(notice) = self.props.notice.clone() {
            let index = messages.len();
            let loading_notice =
                notice == crate::shell::runtime_data::model_picker::LOADING_MODEL_STATUS;
            messages.push(
                div()
                    .id(format!("{}.status-{index}", self.props.id_prefix))
                    .w_full()
                    .min_w_0()
                    .role(gpui::Role::Status)
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .when(loading_notice, |this| {
                        this.flex().items_center().gap(px(spacing::SM)).child(
                            crate::hull_spinner::hull_spinner(
                                crate::theme::HULL_SPINNER_INLINE_SIZE,
                                theme,
                                true,
                            ),
                        )
                    })
                    .child(notice)
                    .into_any_element(),
            );
        }
        messages
    }

    pub(crate) fn recovery_notice_view(
        notice: ComposerRecoveryNotice,
        focus_handles: &[FocusHandle],
        theme: &Theme,
        id_prefix: &str,
    ) -> impl IntoElement {
        let actions = notice
            .actions
            .iter()
            .zip(focus_handles)
            .enumerate()
            .map(|(index, (action, focus))| {
                let listener = action.listener.clone();
                let label = action.label.as_str();
                gpui_kit::base::Button::new(format!("{id_prefix}.recovery-action-{index}"))
                    .track_focus(focus)
                    .accessibility_label(label.to_owned())
                    .disabled(notice.busy)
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
                    .styles(|styles| {
                        styles.disabled(|style| {
                            style
                                .bg(theme.disabled_surface)
                                .border_color(theme.disabled_border)
                                .text_color(theme.disabled_text)
                        })
                    })
                    .when(!notice.busy, |button| {
                        button.hover(|style| style.bg(theme.hover))
                    })
                    .child(label.to_owned())
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_start()
            .justify_between()
            .gap(px(spacing::SM))
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(
                div()
                    .min_w(px(RECOVERY_NOTICE_MIN_MESSAGE_WIDTH))
                    .flex_1()
                    .id(format!("{id_prefix}.recovery-status"))
                    .role(gpui::Role::Status)
                    .text_color(theme.status_waiting)
                    .child(notice.message),
            )
            .children(actions)
            .when(notice.busy, |row| {
                row.child(div().flex_shrink_0().child(notice.action_label))
            })
    }

    pub(super) fn recovery_notice_element(
        props: &ComposerPillProps,
        theme: &Theme,
    ) -> Option<gpui::AnyElement> {
        props.recovery_notice.clone().map(|notice| {
            Self::recovery_notice_view(
                notice,
                &props.focus_handles.recovery_actions,
                theme,
                &props.id_prefix,
            )
            .into_any_element()
        })
    }
}
