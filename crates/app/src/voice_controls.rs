use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, ClickEvent, FocusHandle, KeyDownEvent, Styled, Window, div, prelude::*, px,
};
use gpui_component::spinner::Spinner;
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    tooltip::Tooltip,
};

use crate::{
    composer_pill::{ComposerPillFocusHandles, Listener},
    theme::{
        COMPOSER_ACTION_SIZE, CONTROL_HEIGHT_SM, CONTROL_RADIUS, HULL_SPINNER_INLINE_SIZE,
        ICON_SIZE_SM, META_SIZE, Theme, spacing,
    },
};

mod fixture;
#[cfg(test)]
pub(crate) use fixture::run_capture_fixture_child;
pub(crate) use fixture::{
    capture_fixture_active, capture_fixture_elapsed_seconds, capture_fixture_state,
    simulated_marker,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum DictateKeyPhase {
    #[default]
    Idle,
    Pending,
    Holding,
}

pub(crate) const HOLD_TO_TALK_THRESHOLD: std::time::Duration =
    std::time::Duration::from_millis(250);
pub(crate) const MODEL_MISSING_MESSAGE: &str = "To record, run hull voice install in Terminal.";
pub(crate) const MODEL_MISSING_TOOLTIP: &str = MODEL_MISSING_MESSAGE;
/// The one place a voice failure becomes words. `draft` names what stays unchanged.
pub(crate) fn voice_error_message(
    error: &crate::shell::runtime_data::VoiceTaskError,
    draft: &str,
) -> String {
    use crate::shell::runtime_data::VoiceTaskError;
    use hull_runtime::VoiceOperationError as Op;
    match error {
        VoiceTaskError::Operation(Op::ModelMissing) => MODEL_MISSING_MESSAGE.to_owned(),
        VoiceTaskError::Operation(Op::ModelUnavailable) => {
            "The local voice model is unavailable. Check the installation and try again."
                .to_owned()
        }
        VoiceTaskError::Operation(Op::MicrophoneUnavailable) => "Microphone access or the input device is unavailable. Check system permission and try again.".to_owned(),
        VoiceTaskError::Operation(Op::Busy) => {
            "Another voice session is already active. Cancel it before recording again.".to_owned()
        }
        VoiceTaskError::Operation(Op::RuntimeStopping) | VoiceTaskError::ExecutorStopped => {
            "Hull is shutting down. Reopen it to record again.".to_owned()
        }
        VoiceTaskError::Operation(Op::Cancelled) => {
            format!("Recording was cancelled. Your {draft} is unchanged.")
        }
        _ => format!(
            "Voice capture or local transcription failed. Your {draft} is unchanged. Try again."
        ),
    }
}

pub(crate) const VOICE_CANCELING_STATUS: &str = "Canceling…";

pub(crate) fn duration_limit_notice() -> String {
    format!(
        "Stopped at {} seconds. Dictate again to continue.",
        hull_runtime::MAX_VOICE_RECORDING_DURATION.as_secs()
    )
}

pub(crate) const fn voice_record_enabled(model_missing: bool) -> bool {
    !model_missing
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum VoiceControlState {
    #[default]
    Hidden,
    Ready,
    Starting,
    Cancelling,
    Recording,
    Transcribing,
    Draft,
    DraftEdited,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum RecordingCancelVisibility {
    #[default]
    Visible,
    Hidden,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum VoiceControlPreview {
    #[default]
    Live,
    Simulated,
}

impl VoiceControlPreview {
    const fn is_simulated(self) -> bool {
        matches!(self, Self::Simulated)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VoiceStatusSource {
    External,
    Fixture,
}

impl VoiceControlState {
    pub(crate) const fn is_busy(self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Cancelling | Self::Recording | Self::Transcribing
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoiceToggleAction {
    Start,
    Stop,
    Cancel,
    Ignore,
}

pub(crate) fn voice_toggle_action(state: VoiceControlState) -> VoiceToggleAction {
    match state {
        VoiceControlState::Ready | VoiceControlState::Failed => VoiceToggleAction::Start,
        VoiceControlState::Starting => VoiceToggleAction::Cancel,
        VoiceControlState::Recording => VoiceToggleAction::Stop,
        VoiceControlState::Hidden
        | VoiceControlState::Cancelling
        | VoiceControlState::Transcribing
        | VoiceControlState::Draft
        | VoiceControlState::DraftEdited => VoiceToggleAction::Ignore,
    }
}

pub(crate) fn format_recording_elapsed(elapsed: std::time::Duration) -> String {
    format!("{}:{:02}", elapsed.as_secs() / 60, elapsed.as_secs() % 60)
}

#[derive(Clone, Default)]
pub(crate) struct VoiceControlHandlers {
    pub record: Option<Listener>,
    pub stop: Option<Listener>,
    pub cancel: Option<Listener>,
    pub discard: Option<Listener>,
    pub hold_press: Option<Listener>,
    pub hold_release: Option<Listener>,
}

pub(crate) struct VoiceControlProps<'a> {
    pub id_prefix: &'a str,
    pub state: VoiceControlState,
    pub preview: VoiceControlPreview,
    pub status_source: VoiceStatusSource,
    pub recording_cancel_visibility: RecordingCancelVisibility,
    pub status: Option<String>,
    pub new_work_recording_presentation: bool,
    pub disabled_reason: Option<String>,
    pub shortcut: Option<String>,
    pub handlers: &'a VoiceControlHandlers,
    pub record_enabled: bool,
    pub focus_handles: Option<&'a ComposerPillFocusHandles>,
    pub action_focus: Option<&'a FocusHandle>,
    pub stop_focus: Option<&'a FocusHandle>,
    pub theme: &'a Theme,
    pub window: Option<&'a Window>,
}

struct ButtonSpec {
    suffix: &'static str,
    label: &'static str,
    icon: IconName,
    handler: Option<Listener>,
    focus: Option<FocusHandle>,
    tooltip: String,
    icon_color: Option<gpui::Rgba>,
    show_shortcut: bool,
    primary: bool,
    pointer_started: Option<Rc<Cell<Option<Instant>>>>,
    hold_click_pending: Option<Rc<Cell<bool>>>,
    hold_press: Option<Listener>,
}

fn focusable(
    button: AnyElement,
    focus: Option<&FocusHandle>,
    handler: Option<Listener>,
    window: Option<&Window>,
    theme: &Theme,
) -> AnyElement {
    if let (Some(focus), Some(handler), Some(window)) = (focus, handler, window) {
        div()
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if is_unmodified_activation(event) {
                    handler(&ClickEvent::default(), window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(crate::theme::focus_ring(button, focus, window, theme))
            .into_any_element()
    } else {
        button
    }
}

fn is_unmodified_activation(event: &KeyDownEvent) -> bool {
    !event.is_held
        && matches!(event.keystroke.key.as_str(), "enter" | "space")
        && !event.keystroke.modifiers.platform
        && !event.keystroke.modifiers.control
        && !event.keystroke.modifiers.alt
        && !event.keystroke.modifiers.shift
        && !event.keystroke.modifiers.function
}

fn should_dispatch_record_click(
    event: &ClickEvent,
    held_for: Option<Duration>,
    hold_click_pending: &Cell<bool>,
) -> bool {
    if !matches!(event, ClickEvent::Mouse(_)) {
        return true;
    }

    let released_after_hold = hold_click_pending.replace(false);
    !released_after_hold && held_for.is_none_or(|duration| duration < HOLD_TO_TALK_THRESHOLD)
}

fn start_pointer_record_hold(
    pointer_started: &Cell<Option<Instant>>,
    hold_click_pending: &Cell<bool>,
) {
    pointer_started.set(Some(Instant::now()));
    hold_click_pending.set(false);
}

fn finish_pointer_record_hold(
    pointer_started: &Cell<Option<Instant>>,
    hold_click_pending: &Cell<bool>,
    ended_outside: bool,
) {
    let held_for = pointer_started.take().map(|started| started.elapsed());
    hold_click_pending
        .set(!ended_outside && held_for.is_some_and(|duration| duration >= HOLD_TO_TALK_THRESHOLD));
}

fn record_tooltip(reason: &str, shortcut: Option<&str>, enabled: bool) -> String {
    if enabled {
        shortcut.map_or_else(|| reason.to_owned(), |chord| format!("{reason} · {chord}"))
    } else {
        reason.to_owned()
    }
}

fn dictate_button_presentation(
    button: Button,
    props: &VoiceControlProps<'_>,
    new_work_dictate: bool,
) -> Button {
    if !new_work_dictate {
        return button.size(px(COMPOSER_ACTION_SIZE));
    }
    let button = button
        .label("Dictate")
        .small()
        .h(px(CONTROL_HEIGHT_SM))
        .px(px(spacing::SM))
        .gap(px(spacing::XS));
    if let Some(shortcut) = props.shortcut.clone() {
        button.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(props.theme.text_muted)
                .child(shortcut),
        )
    } else {
        button
    }
}

fn voice_button_tooltip(
    props: &VoiceControlProps<'_>,
    tooltip: String,
    show_shortcut: bool,
) -> String {
    if show_shortcut {
        record_tooltip(&tooltip, props.shortcut.as_deref(), props.record_enabled)
    } else {
        tooltip
    }
}

fn render_button(props: &VoiceControlProps<'_>, spec: ButtonSpec) -> Option<AnyElement> {
    let handler = spec.handler.clone();
    if handler.is_none() && !props.preview.is_simulated() {
        return None;
    }
    let id = format!("{}.{}", props.id_prefix, spec.suffix);
    let tooltip = voice_button_tooltip(props, spec.tooltip, spec.show_shortcut);
    let active_handler = if props.preview.is_simulated()
        || (spec.suffix == "voice-record" && !props.record_enabled)
    {
        None
    } else {
        handler
    };
    let key_handler = active_handler.clone();
    let selector = id.clone();
    let accessibility_label = match (&props.disabled_reason, spec.suffix) {
        (Some(reason), "voice-record") => format!("{} unavailable: {reason}", spec.label),
        _ => spec.label.to_owned(),
    };
    let new_work_stop = props.new_work_recording_presentation && spec.suffix == "voice-stop";
    let new_work_dictate = props.new_work_recording_presentation && spec.suffix == "voice-record";
    let mut control = dictate_button_presentation(
        Button::new(id.clone())
            .debug_selector(move || selector)
            .accessibility_id(id.clone())
            .accessibility_label(accessibility_label)
            .icon(spec.icon),
        props,
        new_work_dictate,
    )
    .border_1()
    .border_color(props.theme.border)
    .rounded(px(CONTROL_RADIUS))
    .tab_stop(spec.focus.is_none())
    .when(spec.suffix == "voice-record", |button| {
        button.disabled(!props.record_enabled)
    })
    .when(props.preview.is_simulated() && !new_work_stop, |button| {
        button.disabled(true)
    })
    .when_some(active_handler, |button, handler| {
        button.on_click(move |event, window, cx| handler(event, window, cx))
    });
    if spec.suffix == "voice-record"
        && props.record_enabled
        && !props.preview.is_simulated()
        && let Some(pointer_started) = spec.pointer_started.clone()
    {
        let hold_press = spec.hold_press.clone();
        let hold_click_pending = spec.hold_click_pending.clone();
        control = control.on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
            if let Some(pending) = &hold_click_pending {
                start_pointer_record_hold(pointer_started.as_ref(), pending.as_ref());
            } else {
                pointer_started.set(Some(Instant::now()));
            }
            if let Some(handler) = &hold_press {
                handler(&ClickEvent::default(), window, cx);
            }
        });
    }
    control = if spec.primary {
        control.primary()
    } else {
        control.ghost()
    };
    if new_work_stop {
        control = control
            .danger()
            .bg(props.theme.status_error)
            .border_color(props.theme.status_error)
            .text_color(props.theme.bg);
    }
    if let Some(focus) = spec.focus.as_ref() {
        control = control.track_focus(focus);
    }
    if let Some(color) = spec.icon_color {
        control = control.text_color(color);
    }
    let tooltip_id = format!("{id}.tooltip");
    let control = if props.preview.is_simulated()
        || (spec.suffix == "voice-record" && !props.record_enabled)
    {
        div()
            .id(tooltip_id)
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .child(control)
            .into_any_element()
    } else {
        control.tooltip(tooltip).into_any_element()
    };
    Some(focusable(
        control,
        spec.focus.as_ref(),
        key_handler,
        props.window,
        props.theme,
    ))
}

fn status_element(
    status: String,
    theme: &Theme,
    id_prefix: &str,
    announce: bool,
    simulated_preview: bool,
) -> AnyElement {
    let id = if announce {
        format!("{id_prefix}.voice-status")
    } else {
        format!("{id_prefix}.voice-recording-clock")
    };
    let selector = id.clone();
    let simulated_label = status.clone();
    let element = div()
        .id(id)
        .debug_selector(move || selector)
        .when(simulated_preview, |this| this.aria_label(simulated_label))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .min_w_0()
        .flex_1()
        .truncate();
    if announce {
        let full_status = status.clone();
        let element =
            element.tooltip(move |window, cx| Tooltip::new(full_status.clone()).build(window, cx));
        element
            .role(gpui::Role::Status)
            .child(status)
            .into_any_element()
    } else {
        element.child(status).into_any_element()
    }
}

pub(crate) fn status_line(
    status: String,
    theme: &Theme,
    id_prefix: &str,
    announce: bool,
) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .child(status_element(status, theme, id_prefix, announce, false))
        .into_any_element()
}

fn render_discard(props: &VoiceControlProps<'_>) -> Option<AnyElement> {
    let handler = props.handlers.discard.clone();
    if handler.is_none() && !props.preview.is_simulated() {
        return None;
    }
    let label = if props.state == VoiceControlState::DraftEdited {
        "Keep edits"
    } else {
        "Discard draft"
    };
    let id = format!("{}.voice-discard", props.id_prefix);
    let control = Button::new(id.clone())
        .accessibility_id(id)
        .accessibility_label(label)
        .label(label)
        .small()
        .ghost()
        .rounded(px(CONTROL_RADIUS))
        .tab_stop(false)
        .when(props.preview.is_simulated(), |button| button.disabled(true))
        .when_some(handler.clone(), |button, handler| {
            button.on_click(move |event, window, cx| handler(event, window, cx))
        })
        .into_any_element();
    Some(focusable(
        control,
        props.focus_handles.map(|handles| &handles.voice_discard),
        handler,
        props.window,
        props.theme,
    ))
}

pub(crate) fn render_voice_controls(props: &VoiceControlProps<'_>) -> Option<AnyElement> {
    if let Some(state) = capture_fixture_state() {
        return fixture::render(props, state);
    }
    render_voice_controls_inner(props)
}

fn render_voice_controls_inner(props: &VoiceControlProps<'_>) -> Option<AnyElement> {
    if props.state == VoiceControlState::Hidden {
        return None;
    }
    let pointer_started = Rc::new(Cell::new(None::<Instant>));
    let hold_click_pending = Rc::new(Cell::new(false));
    let mut status = props.status.clone();
    let mut children = match props.state {
        VoiceControlState::Hidden => return None,
        VoiceControlState::Ready | VoiceControlState::Failed => {
            render_ready_control(props, pointer_started.clone(), hold_click_pending.clone())
                .into_iter()
                .collect()
        }
        VoiceControlState::Starting | VoiceControlState::Transcribing => {
            render_cancel_control(props, false).into_iter().collect()
        }
        VoiceControlState::Cancelling => Vec::new(),
        VoiceControlState::Recording => render_recording_controls(props, status.take()),
        VoiceControlState::Draft | VoiceControlState::DraftEdited => {
            render_discard(props).into_iter().collect()
        }
    };
    if props.state == VoiceControlState::Transcribing {
        children.push(
            div()
                .id(format!("{}.voice-transcribing-indicator", props.id_prefix))
                .flex_shrink_0()
                .text_color(props.theme.text_muted)
                .child(
                    Spinner::new()
                        .with_size(gpui::px(HULL_SPINNER_INLINE_SIZE))
                        .color(
                            (if props.theme.increase_contrast {
                                props.theme.text
                            } else {
                                props.theme.text_muted
                            })
                            .into(),
                        ),
                )
                .into_any_element(),
        );
    }
    if let Some(status) = status.filter(|text| !text.is_empty()) {
        children.push(status_element(
            status,
            props.theme,
            props.id_prefix,
            props.state != VoiceControlState::Recording,
            props.preview.is_simulated(),
        ));
    }
    if props.preview.is_simulated() && props.status_source == VoiceStatusSource::Fixture {
        children.push(fixture::simulated_marker(props.theme, props.id_prefix));
    }
    let controls = div()
        .id(format!("{}.voice-controls", props.id_prefix))
        .flex()
        .items_center()
        .min_w_0()
        .flex_1()
        .gap(px(spacing::XS))
        .children(children)
        .on_mouse_up(gpui::MouseButton::Left, {
            let handler = props.handlers.hold_release.clone();
            let pointer_started = pointer_started.clone();
            let hold_click_pending = hold_click_pending.clone();
            move |_, window, cx| {
                finish_pointer_record_hold(
                    pointer_started.as_ref(),
                    hold_click_pending.as_ref(),
                    false,
                );
                if let Some(handler) = &handler {
                    handler(&ClickEvent::default(), window, cx);
                }
            }
        })
        .on_mouse_up_out(gpui::MouseButton::Left, {
            let handler = props.handlers.hold_release.clone();
            let pointer_started = pointer_started.clone();
            let hold_click_pending = hold_click_pending.clone();
            move |_, window, cx| {
                finish_pointer_record_hold(
                    pointer_started.as_ref(),
                    hold_click_pending.as_ref(),
                    true,
                );
                if let Some(handler) = &handler {
                    handler(&ClickEvent::default(), window, cx);
                }
            }
        });
    Some(controls.into_any_element())
}

fn render_ready_control(
    props: &VoiceControlProps<'_>,
    pointer_started: Rc<Cell<Option<Instant>>>,
    hold_click_pending: Rc<Cell<bool>>,
) -> Option<AnyElement> {
    let hold_press = props.handlers.hold_press.clone();
    let handler =
        if let (Some(handler), Some(_)) = (props.handlers.record.clone(), hold_press.as_ref()) {
            let pointer_started = pointer_started.clone();
            let hold_click_pending_for_click = hold_click_pending.clone();
            Some(Rc::new(
                move |event: &ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                    let held_for = pointer_started.get().map(|started| started.elapsed());
                    if !should_dispatch_record_click(
                        event,
                        held_for,
                        hold_click_pending_for_click.as_ref(),
                    ) {
                        return;
                    }
                    handler(event, window, cx);
                },
            ) as crate::composer_pill::Listener)
        } else {
            props.handlers.record.clone()
        };
    render_button(
        props,
        ButtonSpec {
            suffix: "voice-record",
            label: "Dictate",
            icon: IconName::Mic,
            handler,
            focus: props
                .action_focus
                .cloned()
                .or_else(|| props.focus_handles.map(|handles| handles.voice.clone())),
            tooltip: props
                .disabled_reason
                .clone()
                .unwrap_or_else(|| "Dictate".into()),
            icon_color: None,
            show_shortcut: true,
            primary: false,
            pointer_started: hold_press.as_ref().map(|_| pointer_started),
            hold_click_pending: hold_press.as_ref().map(|_| hold_click_pending),
            hold_press,
        },
    )
}

fn render_cancel_control(props: &VoiceControlProps<'_>, recording: bool) -> Option<AnyElement> {
    render_button(
        props,
        ButtonSpec {
            suffix: "voice-cancel",
            label: if recording {
                "Cancel recording"
            } else {
                "Cancel voice capture"
            },
            icon: IconName::Close,
            handler: props.handlers.cancel.clone(),
            focus: props.action_focus.cloned().or_else(|| {
                props
                    .focus_handles
                    .map(|handles| handles.voice_cancel.clone())
            }),
            tooltip: if recording {
                "Cancel recording and discard captured audio (Esc)".into()
            } else {
                "Cancel voice capture (Esc)".into()
            },
            icon_color: None,
            show_shortcut: false,
            primary: false,
            pointer_started: None,
            hold_click_pending: None,
            hold_press: None,
        },
    )
}

fn render_stop_control(props: &VoiceControlProps<'_>) -> Option<AnyElement> {
    let new_work = props.new_work_recording_presentation;
    render_button(
        props,
        ButtonSpec {
            suffix: "voice-stop",
            label: if new_work {
                "Stop recording"
            } else {
                "Stop and transcribe"
            },
            icon: IconName::Square,
            handler: props.handlers.stop.clone(),
            focus: props.stop_focus.cloned().or_else(|| {
                props
                    .focus_handles
                    .map(|handles| handles.voice_stop.clone())
            }),
            tooltip: if new_work {
                "Stop recording (Esc)".into()
            } else {
                "Stop and transcribe".into()
            },
            icon_color: Some(if new_work {
                props.theme.bg
            } else {
                props.theme.accent
            }),
            show_shortcut: false,
            primary: true,
            pointer_started: None,
            hold_click_pending: None,
            hold_press: None,
        },
    )
}

fn render_recording_controls(
    props: &VoiceControlProps<'_>,
    status: Option<String>,
) -> Vec<AnyElement> {
    let indicator = div()
        .id(format!("{}.voice-recording-indicator", props.id_prefix))
        .size(px(COMPOSER_ACTION_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .when(!props.new_work_recording_presentation, |indicator| {
            indicator
                .border_1()
                .border_color(props.theme.accent)
                .rounded(px(CONTROL_RADIUS))
                .text_color(props.theme.accent)
        })
        .when(props.new_work_recording_presentation, |indicator| {
            indicator.text_color(props.theme.text_muted)
        })
        .role(gpui::Role::Status)
        .aria_label("Recording")
        .child(Icon::new(IconName::Mic).size(px(ICON_SIZE_SM)))
        .into_any_element();
    std::iter::once(indicator)
        .chain(status.filter(|text| !text.is_empty()).map(|text| {
            status_element(
                text,
                props.theme,
                props.id_prefix,
                false,
                props.preview.is_simulated(),
            )
        }))
        .chain(render_stop_control(props))
        .chain(
            (props.recording_cancel_visibility == RecordingCancelVisibility::Visible)
                .then(|| render_cancel_control(props, true))
                .flatten(),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictate_toggles_only_between_ready_starting_and_recording() {
        for (state, expected) in [
            (VoiceControlState::Ready, VoiceToggleAction::Start),
            (VoiceControlState::Failed, VoiceToggleAction::Start),
            (VoiceControlState::Starting, VoiceToggleAction::Cancel),
            (VoiceControlState::Recording, VoiceToggleAction::Stop),
            (VoiceControlState::Cancelling, VoiceToggleAction::Ignore),
            (VoiceControlState::Transcribing, VoiceToggleAction::Ignore),
            (VoiceControlState::Draft, VoiceToggleAction::Ignore),
            (VoiceControlState::DraftEdited, VoiceToggleAction::Ignore),
            (VoiceControlState::Hidden, VoiceToggleAction::Ignore),
        ] {
            assert_eq!(voice_toggle_action(state), expected, "{state:?}");
        }
    }

    #[test]
    fn missing_voice_model_disables_record_control() {
        assert!(voice_record_enabled(false));
        assert!(!voice_record_enabled(true));
        assert_eq!(
            MODEL_MISSING_MESSAGE,
            "To record, run hull voice install in Terminal."
        );
        assert_eq!(
            MODEL_MISSING_TOOLTIP,
            "To record, run hull voice install in Terminal."
        );
        assert_eq!(
            record_tooltip(MODEL_MISSING_TOOLTIP, Some("⌘⇧D"), false),
            MODEL_MISSING_TOOLTIP
        );
        assert_eq!(
            record_tooltip("Dictate", Some("⌘⇧D"), true),
            "Dictate · ⌘⇧D"
        );
    }

    #[test]
    fn recording_elapsed_uses_minute_and_second_digits() {
        assert_eq!(format_recording_elapsed(Duration::from_secs(7)), "0:07");
        assert_eq!(format_recording_elapsed(Duration::from_secs(125)), "2:05");
    }

    #[test]
    fn pointer_hold_suppresses_only_its_followup_mouse_click() {
        let short_mouse_click = ClickEvent::Mouse(gpui::MouseClickEvent::default());
        let long_mouse_click = ClickEvent::Mouse(gpui::MouseClickEvent::default());
        let pointer_started = Cell::new(None);
        let pending = Cell::new(false);

        // GPUI can deliver the button click before the parent sees mouse-up.
        pending.set(true);
        start_pointer_record_hold(&pointer_started, &pending);
        pointer_started.set(Some(
            Instant::now()
                .checked_sub(HOLD_TO_TALK_THRESHOLD)
                .expect("test clock has passed the hold threshold"),
        ));
        assert!(!should_dispatch_record_click(
            &long_mouse_click,
            pointer_started.get().map(|started| started.elapsed()),
            &pending,
        ));
        finish_pointer_record_hold(&pointer_started, &pending, false);
        assert!(pointer_started.get().is_none());
        assert!(pending.get());

        // A new press clears any release marker left by the earlier event order.
        start_pointer_record_hold(&pointer_started, &pending);
        assert!(should_dispatch_record_click(
            &short_mouse_click,
            Some(HOLD_TO_TALK_THRESHOLD.saturating_sub(Duration::from_millis(1))),
            &pending,
        ));

        // GPUI can also deliver parent mouse-up before the button click.
        pointer_started.set(Some(
            Instant::now()
                .checked_sub(HOLD_TO_TALK_THRESHOLD)
                .expect("test clock has passed the hold threshold"),
        ));
        finish_pointer_record_hold(&pointer_started, &pending, false);
        assert!(!should_dispatch_record_click(
            &long_mouse_click,
            None,
            &pending,
        ));
        assert!(!pending.get());
        assert!(should_dispatch_record_click(
            &short_mouse_click,
            None,
            &pending
        ));
        pending.set(true);
        assert!(should_dispatch_record_click(
            &ClickEvent::default(),
            None,
            &pending
        ));
        assert!(
            pending.get(),
            "keyboard activation must not consume mouse state"
        );
    }
}
