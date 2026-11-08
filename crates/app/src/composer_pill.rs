use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gpui::{
    Animation, AnimationExt as _, App, ClickEvent, Entity, FocusHandle, Focusable, FontFeatures,
    RenderOnce, Styled, Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable, Icon, IconName, Selectable, Sizable,
    button::{Button, ButtonVariants},
    input::{IndentInline, OutdentInline, Textarea, TextareaState},
    menu::{DropdownMenu, PopupMenuItem},
};
use hull_core::SeatModelTarget;

use crate::hull_spinner::{hull_spinner, hull_spinner_inked};
use crate::keymap::{self, ActionId, KeymapState};
use crate::theme::{
    BODY_SIZE, COMPOSER_ACTION_SIZE, CONTROL_HEIGHT, CONTROL_HEIGHT_SM, CONTROL_RADIUS,
    HULL_SPINNER_INLINE_SIZE, ICON_SIZE_SM, META_SIZE, SURFACE_RADIUS, Theme, spacing,
};
use crate::voice_controls::{
    RecordingCancelVisibility, VoiceControlHandlers, VoiceControlState, render_voice_controls,
};

mod model_chip;
mod model_menu;

const MIN_LINES: usize = 3;
const MAX_LINES: usize = 10;
const LINE_HEIGHT: f32 = 20.0;
const APPROX_CHARS_PER_LINE: usize = 72;
const CHIP_LABEL_MAX_CHARS: usize = 29;
const CHIP_MAX_WIDTH: f32 = 240.0;
const CHIP_LABEL_MAX_WIDTH: f32 = 184.0;
pub(crate) const NEW_WORK_EXAMPLES: [(&str, &str); 3] = [
    ("Fix a bug", "Fix this bug: "),
    (
        "Review a change",
        "Review the latest change and list any problems.",
    ),
    (
        "Explain this project",
        "Explain how this project is organised and where to start.",
    ),
];

fn progress_indicator(progress: String, theme: &Theme) -> impl IntoElement {
    div()
        .id("composer-progress-status")
        .role(gpui::Role::Status)
        .flex()
        .items_center()
        .gap(px(spacing::ICON_GAP))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(hull_spinner(HULL_SPINNER_INLINE_SIZE, theme, true))
        .child(progress)
}

pub(crate) type Listener = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub(crate) type KeyListener = Rc<dyn Fn(&gpui::KeyDownEvent, &mut Window, &mut App)>;
pub(crate) type ModelMenuState = Rc<RefCell<Option<Entity<model_menu::ModelMenu>>>>;
pub(crate) type ModelChoiceListener = Rc<dyn Fn(&SeatModelTarget, &mut Window, &mut App)>;
pub(crate) type ModelMenuOpenListener = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

#[derive(Clone)]
pub(crate) struct ModelPickerChoice {
    pub label: String,
    pub detail: String,
    pub target: Option<SeatModelTarget>,
    pub selected: bool,
    pub disabled_reason: Option<String>,
}

#[derive(Clone)]
pub(crate) struct ComposerPillFocusHandles {
    pub close: FocusHandle,
    pub project: FocusHandle,
    pub seat: FocusHandle,
    pub model: FocusHandle,
    pub provider_settings: FocusHandle,
    pub model_chip_state: Rc<Cell<ModelChipState>>,
    pub voice: FocusHandle,
    pub voice_cancel: FocusHandle,
    pub voice_stop: FocusHandle,
    pub voice_discard: FocusHandle,
    pub send: FocusHandle,
    pub examples: Vec<FocusHandle>,
    pub recovery_actions: Vec<FocusHandle>,
}

#[derive(Clone)]
pub(crate) struct ComposerRecoveryAction {
    pub label: String,
    pub listener: Listener,
}

#[derive(Clone)]
pub(crate) struct ComposerRecoveryNotice {
    pub message: String,
    pub action_label: String,
    pub actions: Vec<ComposerRecoveryAction>,
    pub busy: bool,
}

fn recovery_action_is_visible(notice: &ComposerRecoveryNotice) -> bool {
    !notice.action_label.trim().is_empty() && (notice.busy || !notice.actions.is_empty())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ComposerFocusMode {
    Modal,
    Inline,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ModelChipState {
    Ready,
    Quiet,
    Loading,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ModelFocusTarget {
    Picker,
    ProviderSettings,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UnavailablePickerPolicy {
    PreferProviderSettings,
    KeepPicker,
}

fn model_focus_target(
    state: ModelChipState,
    model_picker_enabled: bool,
    has_model_menu_handler: bool,
    has_provider_settings_handler: bool,
    unavailable_picker_policy: UnavailablePickerPolicy,
) -> Option<ModelFocusTarget> {
    if state == ModelChipState::Unavailable {
        if model_picker_enabled
            && has_model_menu_handler
            && (unavailable_picker_policy == UnavailablePickerPolicy::KeepPicker
                || !has_provider_settings_handler)
        {
            Some(ModelFocusTarget::Picker)
        } else {
            has_provider_settings_handler.then_some(ModelFocusTarget::ProviderSettings)
        }
    } else if matches!(state, ModelChipState::Ready | ModelChipState::Quiet)
        && model_picker_enabled
        && has_model_menu_handler
    {
        Some(ModelFocusTarget::Picker)
    } else {
        None
    }
}

fn move_composer_focus(
    order: &[FocusHandle],
    traps_focus: bool,
    backwards: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(current) = order.iter().position(|focus| focus.is_focused(window)) {
        if traps_focus {
            let next = if backwards {
                if current == 0 {
                    order.len() - 1
                } else {
                    current - 1
                }
            } else {
                (current + 1) % order.len()
            };
            order[next].focus(window, cx);
        } else if backwards && current > 0 {
            order[current - 1].focus(window, cx);
        } else if !backwards && current + 1 < order.len() {
            order[current + 1].focus(window, cx);
        } else if backwards {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
    } else if backwards {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
}

/// Data and stable IDs for one reusable composer pill instance.
#[derive(Clone)]
#[allow(clippy::struct_excessive_bools)] // Independent control visibility and state belong to the parent.
pub(crate) struct ComposerPillProps {
    pub id_prefix: String,
    pub title: Option<String>,
    pub show_examples: bool,
    pub editor: Entity<TextareaState>,
    pub input_label: String,
    pub input_size: f32,
    pub send_label: String,
    pub empty_send_label: String,
    pub max_width: f32,
    pub show_schedule: bool,
    pub show_routine: bool,
    pub routine_selected: bool,
    pub project: Option<String>,
    pub seat: Option<String>,
    pub show_model_chip: bool,
    pub model: String,
    pub model_chip_state: ModelChipState,
    pub model_status_quiet: bool,
    pub model_status: Option<String>,
    pub reserve_model_status_line: bool,
    pub model_choices: Vec<ModelPickerChoice>,
    pub model_menu_open: bool,
    pub model_menu: ModelMenuState,
    pub model_menu_status: Option<String>,
    pub recovery_notice: Option<ComposerRecoveryNotice>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub send_disabled_reason: Option<String>,
    pub stop_active: bool,
    pub stop_disabled: bool,
    pub editor_disabled: bool,
    pub progress: Option<String>,
    pub sending: bool,
    pub model_picker_enabled: bool,
    pub theme: Theme,
    pub schedule_focus: FocusHandle,
    pub routine_focus: FocusHandle,
    pub focus_handles: ComposerPillFocusHandles,
    pub focus_mode: ComposerFocusMode,
}

/// Parent-owned actions keep runtime and store access outside this presentation component.
#[derive(Clone, Default)]
pub(crate) struct ComposerPillHandlers {
    pub close: Option<Listener>,
    pub examples: Vec<Listener>,
    pub project: Option<Listener>,
    pub seat: Option<Listener>,
    pub model: Option<Listener>,
    pub model_choice: Option<ModelChoiceListener>,
    pub model_menu_open: Option<ModelMenuOpenListener>,
    pub open_provider_settings: Option<Listener>,
    pub schedule: Option<Listener>,
    pub schedule_key: Option<KeyListener>,
    pub routine: Option<Listener>,
    pub routine_key: Option<KeyListener>,
    pub send: Option<Listener>,
    pub retry: Option<Listener>,
    pub voice_record: Option<Listener>,
    pub voice_stop: Option<Listener>,
    pub voice_cancel: Option<Listener>,
    pub voice_discard: Option<Listener>,
    pub voice_hold_press: Option<Listener>,
    pub voice_hold_release: Option<Listener>,
    pub capture_key_down: Option<KeyListener>,
    pub key_down: Option<KeyListener>,
}

/// A single-surface, multiline composer. It owns no project, seat, or runtime state.
#[derive(IntoElement)]
pub(crate) struct ComposerPill {
    props: ComposerPillProps,
    handlers: ComposerPillHandlers,
    voice_state: VoiceControlState,
    voice_status: Option<String>,
    voice_disabled_reason: Option<String>,
    voice_record_enabled: bool,
    recording_cancel_visibility: RecordingCancelVisibility,
}

#[derive(Debug, Eq, PartialEq)]
struct ComposerPillPresentation {
    lines: usize,
    ask_is_empty: bool,
    send_disabled: bool,
    send_accessibility_label: String,
}

fn presentation(
    ask: &str,
    sending: bool,
    voice_busy: bool,
    has_send_handler: bool,
    disabled_reason: Option<&str>,
) -> ComposerPillPresentation {
    let lines = ask
        .lines()
        .map(|line| line.chars().count().max(1).div_ceil(APPROX_CHARS_PER_LINE))
        .sum::<usize>()
        .max(1)
        .clamp(MIN_LINES, MAX_LINES);
    let ask_is_empty = ask.trim().is_empty();
    let send_disabled =
        sending || voice_busy || ask_is_empty || !has_send_handler || disabled_reason.is_some();
    let send_accessibility_label = if sending {
        "Sending work".to_owned()
    } else if voice_busy {
        "Send work unavailable: voice capture or transcription is in progress".to_owned()
    } else if let Some(reason) = disabled_reason {
        format!("Send work unavailable: {reason}")
    } else if ask_is_empty {
        "Send work unavailable: Write a task to start".to_owned()
    } else if !has_send_handler {
        "Send work unavailable".to_owned()
    } else {
        "Send work".to_owned()
    };
    ComposerPillPresentation {
        lines,
        ask_is_empty,
        send_disabled,
        send_accessibility_label,
    }
}

impl ComposerPill {
    fn rendered_voice_state(&self) -> VoiceControlState {
        crate::voice_controls::capture_fixture_state().unwrap_or(self.voice_state)
    }

    pub(crate) fn new(props: ComposerPillProps) -> Self {
        Self {
            props,
            handlers: ComposerPillHandlers::default(),
            voice_state: VoiceControlState::Hidden,
            voice_status: None,
            voice_disabled_reason: None,
            voice_record_enabled: true,
            recording_cancel_visibility: RecordingCancelVisibility::Visible,
        }
    }

    pub(crate) fn handlers(mut self, handlers: ComposerPillHandlers) -> Self {
        self.handlers = handlers;
        self
    }

    fn model_menu_actionable(&self) -> bool {
        self.model_focus_target() == Some(ModelFocusTarget::Picker)
    }

    fn unavailable_picker_policy(&self) -> UnavailablePickerPolicy {
        if self.props.model_chip_state == ModelChipState::Unavailable
            && self.props.recovery_notice.as_ref().is_some_and(|notice| {
                notice
                    .actions
                    .iter()
                    .any(|action| action.label.starts_with("Sign in to "))
            })
        {
            UnavailablePickerPolicy::KeepPicker
        } else {
            UnavailablePickerPolicy::PreferProviderSettings
        }
    }

    fn model_focus_target(&self) -> Option<ModelFocusTarget> {
        model_focus_target(
            self.props.model_chip_state,
            self.props.model_picker_enabled,
            self.handlers.model_menu_open.is_some(),
            self.handlers.open_provider_settings.is_some(),
            self.unavailable_picker_policy(),
        )
    }

    pub(crate) fn voice_controls(
        mut self,
        state: VoiceControlState,
        status: Option<String>,
    ) -> Self {
        self.voice_state = state;
        self.voice_status = status;
        self
    }

    pub(crate) fn voice_disabled_reason(mut self, reason: Option<String>) -> Self {
        self.voice_disabled_reason = reason;
        self
    }

    pub(crate) fn voice_record_enabled(mut self, enabled: bool) -> Self {
        self.voice_record_enabled = enabled;
        self
    }

    pub(crate) fn recording_cancel_visibility(
        mut self,
        visibility: RecordingCancelVisibility,
    ) -> Self {
        self.recording_cancel_visibility = visibility;
        self
    }

    fn chip(
        id: String,
        label: String,
        icon: IconName,
        handler: Option<Listener>,
        focus: Option<&FocusHandle>,
        window: &Window,
        theme: &Theme,
    ) -> impl IntoElement {
        if let Some(handler) = handler {
            let accessibility_label = label
                .strip_prefix("Seat · ")
                .map_or_else(|| format!("Choose {label}"), |name| format!("Seat, {name}"));
            let visible_label = crate::format::ellipsize(&label, CHIP_LABEL_MAX_CHARS);
            let key_handler = handler.clone();
            let button = Button::new(id.clone())
                .accessibility_id(id)
                .accessibility_label(accessibility_label)
                .icon(icon)
                .label(visible_label)
                .small()
                .ghost()
                .rounded(px(CONTROL_RADIUS))
                .h(px(CONTROL_HEIGHT_SM))
                .max_w(px(CHIP_MAX_WIDTH))
                .min_w_0()
                .flex_shrink_1()
                .px(px(spacing::ICON_GAP))
                .gap(px(spacing::ICON_GAP))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .border_1()
                .border_color(theme.border)
                .dropdown_caret(true)
                .tab_stop(false)
                .on_click(move |event, window, cx| handler(event, window, cx))
                .into_any_element();
            if let Some(focus) = focus {
                div()
                    .min_w_0()
                    .flex_shrink_1()
                    .on_key_down(move |event, window, cx| {
                        if !event.is_held
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            key_handler(&ClickEvent::default(), window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    })
                    .child(crate::theme::focus_ring(button, focus, window, theme))
                    .into_any_element()
            } else {
                button
            }
        } else {
            let chip = div()
                .id(id)
                .h(px(CONTROL_HEIGHT_SM))
                .px(px(spacing::ICON_GAP))
                .min_w_0()
                .flex_shrink_1()
                .flex()
                .items_center()
                .gap(px(spacing::ICON_GAP))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border)
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(Icon::new(icon).size(px(ICON_SIZE_SM)))
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(CHIP_LABEL_MAX_WIDTH))
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(label),
                );
            if let Some(focus) = focus {
                crate::theme::focus_ring(chip, focus, window, theme).into_any_element()
            } else {
                chip.into_any_element()
            }
        }
    }

    fn routine_button(
        id: String,
        selected: bool,
        handler: Option<Listener>,
        key_handler: Option<KeyListener>,
        focus: &FocusHandle,
        window: &Window,
        theme: &Theme,
    ) -> impl IntoElement {
        let button = Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label("Run now")
            .label("Run now")
            .small()
            .ghost()
            .rounded(px(CONTROL_RADIUS))
            .h(px(CONTROL_HEIGHT))
            .toggled(selected)
            .selected(selected)
            .border_1()
            .border_color(theme.border.opacity(0.))
            .when(selected, |button| {
                button
                    .bg(theme.selected)
                    .border_color(theme.border)
                    .text_color(theme.text)
            })
            .tooltip("Run now")
            .disabled(handler.is_none())
            .tab_stop(false)
            .when_some(handler, |button, handler| {
                button.on_click(move |event, window, cx| handler(event, window, cx))
            });
        div()
            .track_focus(focus)
            .tab_stop(true)
            .focus(|style| {
                style
                    .border_1()
                    .border_color(theme.focus)
                    .rounded(px(CONTROL_RADIUS))
            })
            .on_key_down(move |event, window, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    if let Some(handler) = &key_handler {
                        handler(event, window, cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(crate::theme::focus_ring(
                button.into_any_element(),
                focus,
                window,
                theme,
            ))
    }

    fn schedule_button(
        id: String,
        selected: bool,
        handler: Option<Listener>,
        key_handler: Option<KeyListener>,
        focus: &FocusHandle,
        theme: &Theme,
    ) -> impl IntoElement {
        let button = Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label("Schedule")
            .label("Schedule")
            .small()
            .rounded(px(CONTROL_RADIUS))
            .h(px(CONTROL_HEIGHT))
            .toggled(selected)
            .selected(selected)
            .ghost()
            .border_1()
            .border_color(theme.border.opacity(0.))
            .when(selected, |button| {
                button
                    .bg(theme.selected)
                    .border_color(theme.border)
                    .text_color(theme.text)
            })
            .tooltip("Run on a schedule")
            .disabled(handler.is_none())
            .tab_stop(false)
            .when_some(handler, |button, handler| {
                button.on_click(move |event, window, cx| handler(event, window, cx))
            });
        div()
            .track_focus(focus)
            .tab_stop(true)
            .focus(|style| {
                style
                    .border_1()
                    .border_color(theme.focus)
                    .rounded(px(CONTROL_RADIUS))
            })
            .on_key_down(move |event, window, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    if let Some(handler) = &key_handler {
                        handler(event, window, cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(button)
    }

    fn focusable_control(
        child: gpui::AnyElement,
        focus: &FocusHandle,
        window: &Window,
        theme: &Theme,
        handler: Option<Listener>,
    ) -> gpui::AnyElement {
        let mut wrapper = div();
        if let Some(handler) = handler {
            wrapper = wrapper.on_key_down(move |event, window, cx| {
                if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    handler(&ClickEvent::default(), window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
        }
        wrapper
            .child(crate::theme::focus_ring(child, focus, window, theme))
            .into_any_element()
    }

    fn action_controls(
        &self,
        presentation: &ComposerPillPresentation,
        dictate_shortcut: Option<String>,
        window: &Window,
        theme: &Theme,
    ) -> gpui::AnyElement {
        let id = |suffix: &str| format!("{}.{}", self.props.id_prefix, suffix);
        let send_button = self.send_control(window, theme, presentation);
        let mut actions = div()
            .flex()
            .items_center()
            .justify_end()
            .flex_shrink_0()
            .gap(px(spacing::ICON_GAP))
            .when_some(self.props.progress.clone(), |this, progress| {
                this.child(progress_indicator(progress, theme))
            });
        if self.props.show_routine && self.props.show_schedule {
            actions = actions.child(
                div()
                    .flex()
                    .items_center()
                    .rounded(px(CONTROL_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .child(Self::routine_button(
                        id("routine"),
                        !self.props.routine_selected,
                        self.handlers.routine.clone(),
                        self.handlers.routine_key.clone(),
                        &self.props.routine_focus,
                        window,
                        theme,
                    ))
                    .child(Self::schedule_button(
                        id("schedule"),
                        self.props.routine_selected,
                        self.handlers.schedule.clone(),
                        self.handlers.schedule_key.clone(),
                        &self.props.schedule_focus,
                        theme,
                    )),
            );
        } else if self.props.show_routine {
            actions = actions.child(Self::routine_button(
                id("routine"),
                !self.props.routine_selected,
                self.handlers.routine.clone(),
                self.handlers.routine_key.clone(),
                &self.props.routine_focus,
                window,
                theme,
            ));
        }
        actions
            .when_some(
                self.voice_control_group(&id, dictate_shortcut, window, theme),
                gpui::ParentElement::child,
            )
            .child(send_button)
            .into_any_element()
    }

    fn toolbar(
        &self,
        window: &Window,
        theme: &Theme,
        presentation: &ComposerPillPresentation,
        _schedule_shortcut: Option<String>,
        dictate_shortcut: Option<String>,
    ) -> gpui::AnyElement {
        let id = |suffix: &str| format!("{}.{}", self.props.id_prefix, suffix);
        let model_handler = self
            .props
            .model_picker_enabled
            .then(|| self.handlers.model.clone())
            .flatten();
        let focus_handles = &self.props.focus_handles;
        let project_handler = self.handlers.project.clone();
        let project_focus = project_handler.as_ref().map(|_| &focus_handles.project);
        let seat_handler = self.handlers.seat.clone();
        let seat_focus = seat_handler.as_ref().map(|_| &focus_handles.seat);
        let mut selectors = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(spacing::ICON_GAP))
            .flex_1()
            .min_w(px(0.0))
            .when_some(self.props.project.clone(), |this, project| {
                this.child(Self::chip(
                    id("project"),
                    project,
                    IconName::Folder,
                    project_handler,
                    project_focus,
                    window,
                    theme,
                ))
            })
            .when_some(self.props.seat.clone(), |this, seat| {
                this.child(div().flex_shrink_0().child(Self::chip(
                    id("seat"),
                    seat,
                    IconName::User,
                    seat_handler,
                    seat_focus,
                    window,
                    theme,
                )))
            });
        if self.props.show_model_chip {
            selectors = selectors.child(if self.props.model_picker_enabled {
                self.model_chip(window, theme)
            } else {
                Self::chip(
                    id("model"),
                    self.props.model.clone(),
                    IconName::Cpu,
                    model_handler,
                    None,
                    window,
                    theme,
                )
                .into_any_element()
            });
        }
        let actions = self.action_controls(presentation, dictate_shortcut, window, theme);

        div()
            .w_full()
            .max_w(px(720.))
            .mx_auto()
            .flex()
            .items_start()
            .gap(px(spacing::ICON_GAP))
            .child(selectors)
            .child(actions)
            .into_any_element()
    }

    fn send_control(
        &self,
        window: &Window,
        theme: &Theme,
        presentation: &ComposerPillPresentation,
    ) -> gpui::AnyElement {
        let id = format!("{}.send", self.props.id_prefix);
        let send_fill = if presentation.send_disabled {
            theme.disabled_surface
        } else {
            theme.text
        };
        let send_text = if presentation.send_disabled {
            theme.disabled_text
        } else {
            theme.on_accent
        };
        let send_handler = (!presentation.send_disabled)
            .then(|| self.handlers.send.clone())
            .flatten();
        let tooltip = if self.props.stop_active {
            "Stop (Esc)".to_owned()
        } else if self.props.send_label == "Send work"
            && self.rendered_voice_state() == VoiceControlState::Recording
        {
            "Stop recording first".to_owned()
        } else {
            self.props
                .send_disabled_reason
                .clone()
                .unwrap_or_else(|| presentation.send_accessibility_label.clone())
        };
        let send_button = Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label(presentation.send_accessibility_label.clone())
            .tooltip(tooltip)
            .child(if self.props.stop_active {
                Icon::new(IconName::Square).into_any_element()
            } else if self.props.sending {
                hull_spinner_inked(HULL_SPINNER_INLINE_SIZE, theme, send_text, send_text)
                    .into_any_element()
            } else {
                Icon::new(IconName::ArrowUp).into_any_element()
            })
            .size(px(COMPOSER_ACTION_SIZE))
            .rounded_full()
            .bg(send_fill)
            .text_color(send_text)
            .disabled(presentation.send_disabled || self.handlers.send.is_none())
            .tab_stop(false)
            .when_some(self.handlers.send.clone(), |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .into_any_element();
        let send_button = if let Some(handler) = send_handler {
            Self::focusable_control(
                send_button,
                &self.props.focus_handles.send,
                window,
                theme,
                Some(handler),
            )
        } else {
            send_button
        };
        let selector = format!("{}.send", self.props.id_prefix);
        div()
            .debug_selector(move || selector.clone())
            .child(send_button)
            .into_any_element()
    }

    fn configure_send_accessibility_label(
        &self,
        ask: &str,
        presentation: &mut ComposerPillPresentation,
    ) {
        if self.props.send_label == "Send work" {
            return;
        }
        presentation.send_accessibility_label = if self.props.stop_active {
            "Stop response".to_owned()
        } else if self.props.sending {
            format!("Sending {}", self.props.send_label.to_lowercase())
        } else if let Some(reason) = self.props.send_disabled_reason.as_deref() {
            format!("{} unavailable: {reason}", self.props.send_label)
        } else if ask.trim().is_empty() {
            self.props.empty_send_label.clone()
        } else if presentation.send_disabled {
            format!("{} unavailable", self.props.send_label)
        } else {
            self.props.send_label.clone()
        };
    }

    fn voice_control_group(
        &self,
        id: &impl Fn(&str) -> String,
        shortcut: Option<String>,
        window: &Window,
        theme: &Theme,
    ) -> Option<gpui::AnyElement> {
        let handlers = VoiceControlHandlers {
            record: self.handlers.voice_record.clone(),
            stop: self.handlers.voice_stop.clone(),
            cancel: self.handlers.voice_cancel.clone(),
            discard: self.handlers.voice_discard.clone(),
            hold_press: self.handlers.voice_hold_press.clone(),
            hold_release: self.handlers.voice_hold_release.clone(),
        };
        render_voice_controls(&crate::voice_controls::VoiceControlProps {
            id_prefix: &id("voice"),
            state: self.voice_state,
            preview: crate::voice_controls::VoiceControlPreview::Live,
            status_source: crate::voice_controls::VoiceStatusSource::External,
            recording_cancel_visibility: self.recording_cancel_visibility,
            status: None,
            new_work_recording_presentation: self.props.send_label == "Send work",
            disabled_reason: self.voice_disabled_reason.clone(),
            shortcut,
            handlers: &handlers,
            record_enabled: self.voice_record_enabled,
            focus_handles: Some(&self.props.focus_handles),
            action_focus: None,
            stop_focus: None,
            theme,
            window: Some(window),
        })
    }

    fn focus_order(
        &self,
        presentation: &ComposerPillPresentation,
        recovery_focus: &[FocusHandle],
        examples_visible: bool,
        examples_interactive: bool,
        cx: &mut App,
    ) -> Vec<FocusHandle> {
        let mut order = Vec::new();
        if self.props.title.is_some() && self.handlers.close.is_some() {
            order.push(self.props.focus_handles.close.clone());
        }
        if self
            .props
            .recovery_notice
            .as_ref()
            .is_some_and(|notice| !notice.busy)
        {
            order.extend(recovery_focus.iter().cloned());
        }
        order.push(self.props.editor.read(cx).focus_handle(cx));
        if self.props.show_routine && self.handlers.routine.is_some() {
            order.push(self.props.routine_focus.clone());
        }
        if self.props.show_schedule && self.handlers.schedule.is_some() {
            order.push(self.props.schedule_focus.clone());
        }
        if self.handlers.project.is_some() {
            order.push(self.props.focus_handles.project.clone());
        }
        if self.handlers.seat.is_some() {
            order.push(self.props.focus_handles.seat.clone());
        }
        if self.props.reserve_model_status_line
            && self.props.model_chip_state == ModelChipState::Unavailable
        {
            order.push(self.props.focus_handles.model.clone());
            if !self.props.model_status_quiet && self.handlers.open_provider_settings.is_some() {
                order.push(self.props.focus_handles.provider_settings.clone());
            }
        } else {
            match self.model_focus_target() {
                Some(ModelFocusTarget::Picker) => {
                    order.push(self.props.focus_handles.model.clone());
                }
                Some(ModelFocusTarget::ProviderSettings) => {
                    order.push(self.props.focus_handles.provider_settings.clone());
                }
                None => {}
            }
        }
        match self.voice_state {
            VoiceControlState::Hidden | VoiceControlState::Cancelling => {}
            VoiceControlState::Ready | VoiceControlState::Failed => {
                if self.voice_record_enabled && self.handlers.voice_record.is_some() {
                    order.push(self.props.focus_handles.voice.clone());
                }
            }
            VoiceControlState::Starting | VoiceControlState::Transcribing => {
                if self.handlers.voice_cancel.is_some() {
                    order.push(self.props.focus_handles.voice_cancel.clone());
                }
            }
            VoiceControlState::Recording => {
                if self.handlers.voice_cancel.is_some() {
                    order.push(self.props.focus_handles.voice_cancel.clone());
                }
                if self.handlers.voice_stop.is_some() {
                    order.push(self.props.focus_handles.voice_stop.clone());
                }
            }
            VoiceControlState::Draft | VoiceControlState::DraftEdited => {
                if self.handlers.voice_discard.is_some() {
                    order.push(self.props.focus_handles.voice_discard.clone());
                }
            }
        }
        if !presentation.send_disabled && self.handlers.send.is_some() {
            order.push(self.props.focus_handles.send.clone());
        }
        if examples_visible && examples_interactive {
            order.extend(
                self.props
                    .focus_handles
                    .examples
                    .iter()
                    .take(NEW_WORK_EXAMPLES.len())
                    .zip(self.handlers.examples.iter())
                    .map(|(focus, _)| focus.clone()),
            );
        }
        order
    }

    fn attach_focus_handlers(
        mut pill: gpui::Stateful<gpui::Div>,
        focus_order: Vec<FocusHandle>,
        focus_mode: ComposerFocusMode,
        capture_handler: Option<KeyListener>,
    ) -> gpui::Stateful<gpui::Div> {
        let traps_focus = focus_mode == ComposerFocusMode::Modal;
        let focus_order = Rc::new(focus_order);
        let forward_order = focus_order.clone();
        pill = pill.capture_action(move |_: &IndentInline, window, cx| {
            window.prevent_default();
            move_composer_focus(&forward_order, traps_focus, false, window, cx);
            cx.stop_propagation();
        });
        let reverse_order = focus_order.clone();
        pill = pill.capture_action(move |_: &OutdentInline, window, cx| {
            window.prevent_default();
            move_composer_focus(&reverse_order, traps_focus, true, window, cx);
            cx.stop_propagation();
        });
        pill.capture_key_down(move |event, window, cx| {
            if event.keystroke.key.eq_ignore_ascii_case("tab") {
                window.prevent_default();
                move_composer_focus(
                    &focus_order,
                    traps_focus,
                    event.keystroke.modifiers.shift,
                    window,
                    cx,
                );
                cx.stop_propagation();
            } else if let Some(handler) = &capture_handler {
                handler(event, window, cx);
            }
        })
    }

    fn error_view(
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
            let warning = self.props.model_chip_state == ModelChipState::Unavailable
                && !self.props.model_status_quiet;
            let mut row = div()
                .id(format!("{}.model-status", self.props.id_prefix))
                .debug_selector(|| "model-status-row".to_owned())
                .w_full()
                .min_h(px(CONTROL_HEIGHT_SM))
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
                        .line_clamp(2)
                        .child(status),
                );
            } else {
                row = row.child(div().flex_1().min_w_0());
            }
            if self.props.model_chip_state == ModelChipState::Unavailable
                && !self.props.reserve_model_status_line
                && let Some(sign_in) = self.provider_settings_control(window, theme, false)
            {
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
                VoiceControlState::Recording => Some(format!(
                    "Recording {}",
                    crate::voice_controls::format_recording_elapsed(Duration::from_secs(
                        crate::voice_controls::capture_fixture_elapsed_seconds(),
                    ))
                )),
                VoiceControlState::Transcribing => Some("Transcribing…".to_owned()),
                _ => None,
            } {
                if state == VoiceControlState::Recording && self.props.send_label == "Send work" {
                    row = row.child(Self::recording_status_dot(theme, reduce_motion));
                }
                row = row.child(
                    div()
                        .min_w_0()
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
                let row = div()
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
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
                            .child(status),
                    );
                messages.push(row.into_any_element());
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

    fn status_messages(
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
        window: &Window,
        id_prefix: &str,
    ) -> impl IntoElement {
        let action = if !recovery_action_is_visible(&notice) {
            None
        } else if notice.busy {
            Some(
                div()
                    .flex_shrink_0()
                    .text_color(theme.text_muted)
                    .child(notice.action_label.clone())
                    .into_any_element(),
            )
        } else if let (Some(focus), [action]) = (focus_handles.first(), notice.actions.as_slice()) {
            let listener = action.listener.clone();
            let label = action.label.clone();
            Some(
                gpui_kit::base::Button::new(format!("{id_prefix}.recovery-action"))
                    .track_focus(focus)
                    .accessibility_label(label.clone())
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
                    .hover(|style| style.bg(theme.hover))
                    .child(notice.action_label.clone())
                    .into_any_element(),
            )
        } else if let Some(focus) = focus_handles.first() {
            let actions = notice.actions.clone();
            let label = notice.action_label.clone();
            let button = Button::new(format!("{id_prefix}.recovery-action-menu"))
                .accessibility_label(label.clone())
                .label(label)
                .small()
                .outline()
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, _| {
                    actions.iter().fold(menu, |menu, action| {
                        let listener = action.listener.clone();
                        let item_label = action.label.clone();
                        menu.item(
                            PopupMenuItem::new(item_label)
                                .on_click(move |event, window, cx| listener(event, window, cx)),
                        )
                    })
                });
            Some(
                crate::theme::focus_ring(div().child(button), focus, window, theme)
                    .into_any_element(),
            )
        } else {
            None
        };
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
                    .text_color(theme.status_waiting)
                    .child(notice.message),
            )
    }

    fn recovery_notice_element(
        props: &ComposerPillProps,
        theme: &Theme,
        window: &Window,
    ) -> Option<gpui::AnyElement> {
        props.recovery_notice.clone().map(|notice| {
            Self::recovery_notice_view(
                notice,
                &props.focus_handles.recovery_actions,
                theme,
                window,
                &props.id_prefix,
            )
            .into_any_element()
        })
    }

    fn title_row(&self, window: &Window, theme: &Theme) -> Option<gpui::AnyElement> {
        let title = self.props.title.clone()?;
        let close_handler = self.handlers.close.clone();
        let close_id = format!("{}.close", self.props.id_prefix);
        let close_click_handler = close_handler.clone();
        let close = Button::new(close_id.clone())
            .accessibility_id(close_id)
            .accessibility_label("Close New work")
            .icon(IconName::Close)
            .small()
            .ghost()
            .tooltip("Close (Esc)")
            .text_color(theme.text)
            .tab_stop(false)
            .on_click(move |event, window, cx| {
                if let Some(handler) = &close_click_handler {
                    handler(event, window, cx);
                }
            });
        let close = if close_handler.is_some() {
            Self::focusable_control(
                close.into_any_element(),
                &self.props.focus_handles.close,
                window,
                theme,
                close_handler,
            )
        } else {
            close.into_any_element()
        };
        Some(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(title),
                )
                .child(close)
                .into_any_element(),
        )
    }

    fn example_buttons(
        &self,
        visible: bool,
        interactive: bool,
        window: &Window,
        theme: &Theme,
    ) -> Vec<gpui::AnyElement> {
        if !visible {
            return Vec::new();
        }
        NEW_WORK_EXAMPLES
            .iter()
            .enumerate()
            .map(|(index, (label, _prompt))| {
                let handler = self.handlers.examples.get(index).cloned();
                let click_handler = handler.clone();
                let button_id = format!("{}.example-{index}", self.props.id_prefix);
                let text_color = if theme.dark {
                    theme.text_muted
                } else {
                    theme.on_accent
                };
                let button = Button::new(button_id.clone())
                    .accessibility_id(button_id)
                    .label(*label)
                    .small()
                    .ghost()
                    .rounded(px(CONTROL_RADIUS))
                    .h(px(CONTROL_HEIGHT_SM))
                    .px(px(spacing::SM))
                    .border_1()
                    .border_color(theme.border)
                    .text_color(text_color)
                    .tab_stop(false)
                    .disabled(!interactive || handler.is_none())
                    .on_click(move |event, window, cx| {
                        if let Some(handler) = &click_handler {
                            handler(event, window, cx);
                        }
                    });
                if interactive
                    && handler.is_some()
                    && let Some(focus) = self.props.focus_handles.examples.get(index)
                {
                    Self::focusable_control(
                        button.into_any_element(),
                        focus,
                        window,
                        theme,
                        self.handlers.examples.get(index).cloned(),
                    )
                } else {
                    button.into_any_element()
                }
            })
            .collect()
    }

    fn input_surface(
        &self,
        editor_height: gpui::Pixels,
        title: Option<gpui::AnyElement>,
        voice_busy: bool,
        rendered_voice_state: VoiceControlState,
        composer_focus_active: bool,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(format!("{}.surface", self.props.id_prefix))
            .w_full()
            .max_w(px(self.props.max_width))
            .flex()
            .flex_col()
            .gap(px(if self.props.reserve_model_status_line {
                spacing::SM
            } else {
                spacing::XS
            }))
            .p(px(spacing::SM))
            .rounded(px(SURFACE_RADIUS))
            .border_1()
            .border_color(if composer_focus_active {
                theme.accent
            } else if self.props.send_label == "Send work"
                && rendered_voice_state == VoiceControlState::Recording
                && theme.dark
            {
                theme.border_strong
            } else {
                theme.border
            })
            .bg(theme.raised)
            .shadow_lg()
            .text_color(theme.text)
            .when_some(title, gpui::ParentElement::child)
            .child(
                Textarea::new(&self.props.editor)
                    .appearance(false)
                    .bordered(false)
                    .disabled(self.props.editor_disabled || voice_busy)
                    .bg(gpui::transparent_black())
                    .h(editor_height)
                    .w_full()
                    .text_size(px(self.props.input_size))
                    .text_color(theme.text)
                    .accessibility_id(format!("{}.input", self.props.id_prefix))
                    .aria_label(self.props.input_label.clone()),
            )
    }

    fn composer_container(
        &self,
        recovery_notice: Option<gpui::AnyElement>,
        pill: impl IntoElement,
        examples: Vec<gpui::AnyElement>,
        focus_order: Vec<FocusHandle>,
    ) -> gpui::AnyElement {
        let composer = div()
            .id(format!("{}.composer", self.props.id_prefix))
            .w_full()
            .max_w(px(self.props.max_width))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .when_some(recovery_notice, gpui::ParentElement::child)
            .child(pill)
            .when(!examples.is_empty(), |this| {
                this.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(spacing::XS))
                        .children(examples),
                )
            });
        Self::attach_focus_handlers(
            composer,
            focus_order,
            self.props.focus_mode,
            self.handlers.capture_key_down.clone(),
        )
        .into_any_element()
    }
}

impl RenderOnce for ComposerPill {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.props.theme;
        let editor = self.props.editor.read(cx);
        let ask = editor.value().to_string();
        let editor_focused = editor.focus_handle(cx).is_focused(window);
        let rendered_voice_state = self.rendered_voice_state();
        let voice_busy = matches!(
            rendered_voice_state,
            VoiceControlState::Starting
                | VoiceControlState::Cancelling
                | VoiceControlState::Recording
                | VoiceControlState::Transcribing
        );
        let composer_focus_active = composer_focus_border_active(
            &self.props,
            self.handlers.send.is_some(),
            voice_busy,
            window,
            cx,
        );
        let mut presentation = presentation(
            &ask,
            self.props.sending,
            voice_busy,
            self.handlers.send.is_some(),
            self.props.send_disabled_reason.as_deref(),
        );
        if self.props.stop_active {
            presentation.send_disabled = self.props.stop_disabled || self.handlers.send.is_none();
        }
        self.configure_send_accessibility_label(&ask, &mut presentation);
        let editor_height =
            px(std::iter::repeat_n(LINE_HEIGHT, presentation.lines).sum::<f32>() + 12.0);
        let examples_visible = self.props.show_examples && presentation.ask_is_empty;
        let examples_interactive = examples_visible && !voice_busy && !self.props.sending;
        let schedule_shortcut = cx
            .try_global::<KeymapState>()
            .and_then(|keymap| keymap::display_state_chord(ActionId::ScheduleWork, keymap));
        let dictate_shortcut = cx
            .try_global::<KeymapState>()
            .and_then(|keymap| keymap::display_state_chord(ActionId::Dictate, keymap));
        let toolbar = self.toolbar(
            window,
            &theme,
            &presentation,
            schedule_shortcut,
            dictate_shortcut,
        );
        let focus_order = self.focus_order(
            &presentation,
            &self.props.focus_handles.recovery_actions,
            examples_visible,
            examples_interactive,
            cx,
        );
        let status_messages = self.status_messages(window, &theme, cx.reduce_motion());
        let recovery_notice = Self::recovery_notice_element(&self.props, &theme, window);
        let title = self.title_row(window, &theme);
        let examples = self.example_buttons(examples_visible, examples_interactive, window, &theme);
        let mut pill = self.input_surface(
            editor_height,
            title,
            voice_busy,
            rendered_voice_state,
            composer_focus_active,
            &theme,
        );

        if editor_focused {
            pill = pill.border_2().border_color(theme.focus);
        }

        pill = pill.child(toolbar).children(status_messages);
        pill = pill.when_some(
            Self::error_view(
                self.props.error.clone(),
                self.handlers.retry.clone(),
                &theme,
                &self.props.id_prefix,
            ),
            gpui::ParentElement::child,
        );

        if let Some(handler) = self.handlers.key_down.clone() {
            pill = pill.on_key_down(move |event, window, cx| handler(event, window, cx));
        }
        self.composer_container(recovery_notice, pill, examples, focus_order)
    }
}

fn composer_focus_border_active(
    props: &ComposerPillProps,
    has_send_handler: bool,
    voice_busy: bool,
    window: &Window,
    cx: &mut App,
) -> bool {
    props.editor.read(cx).focus_handle(cx).is_focused(window)
        && !props.sending
        && !voice_busy
        && has_send_handler
        && props.send_disabled_reason.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_prompts_keep_their_labels_and_approved_starters() {
        assert_eq!(
            NEW_WORK_EXAMPLES,
            [
                ("Fix a bug", "Fix this bug: "),
                (
                    "Review a change",
                    "Review the latest change and list any problems."
                ),
                (
                    "Explain this project",
                    "Explain how this project is organised and where to start."
                ),
            ]
        );
    }

    #[test]
    fn actionless_recovery_notice_does_not_render_a_blank_control() {
        let notice = ComposerRecoveryNotice {
            message: "The run state is unknown.".to_owned(),
            action_label: String::new(),
            actions: Vec::new(),
            busy: false,
        };

        assert!(!recovery_action_is_visible(&notice));

        let busy = ComposerRecoveryNotice {
            action_label: "Working…".to_owned(),
            busy: true,
            ..notice
        };
        assert!(recovery_action_is_visible(&busy));
    }

    #[test]
    fn model_focus_tracks_the_action_available_in_each_chip_state() {
        assert_eq!(
            model_focus_target(
                ModelChipState::Ready,
                true,
                true,
                true,
                UnavailablePickerPolicy::PreferProviderSettings,
            ),
            Some(ModelFocusTarget::Picker)
        );
        assert_eq!(
            model_focus_target(
                ModelChipState::Quiet,
                true,
                true,
                true,
                UnavailablePickerPolicy::PreferProviderSettings,
            ),
            Some(ModelFocusTarget::Picker)
        );
        assert_eq!(
            model_focus_target(
                ModelChipState::Loading,
                true,
                true,
                true,
                UnavailablePickerPolicy::PreferProviderSettings,
            ),
            None
        );
        assert_eq!(
            model_focus_target(
                ModelChipState::Unavailable,
                true,
                true,
                true,
                UnavailablePickerPolicy::PreferProviderSettings,
            ),
            Some(ModelFocusTarget::ProviderSettings),
            "the unavailable chip yields to its separate sign-in action"
        );
        assert_eq!(
            model_focus_target(
                ModelChipState::Unavailable,
                true,
                true,
                true,
                UnavailablePickerPolicy::KeepPicker,
            ),
            Some(ModelFocusTarget::Picker)
        );
        assert_eq!(
            model_focus_target(
                ModelChipState::Unavailable,
                true,
                false,
                true,
                UnavailablePickerPolicy::PreferProviderSettings,
            ),
            Some(ModelFocusTarget::ProviderSettings),
            "provider settings remain available when the model menu cannot open"
        );
        assert_eq!(
            model_focus_target(
                ModelChipState::Unavailable,
                false,
                true,
                true,
                UnavailablePickerPolicy::PreferProviderSettings,
            ),
            Some(ModelFocusTarget::ProviderSettings),
            "a disabled picker must not replace the provider-settings action"
        );
        assert_eq!(
            model_focus_target(
                ModelChipState::Unavailable,
                true,
                true,
                false,
                UnavailablePickerPolicy::PreferProviderSettings,
            ),
            Some(ModelFocusTarget::Picker),
            "the unavailable model remains keyboard-accessible without a sign-in action"
        );
    }

    #[test]
    fn line_growth_stays_between_three_and_ten_lines() {
        assert_eq!(presentation("", false, false, true, None).lines, 3);
        assert_eq!(
            presentation(&"x".repeat(216), false, false, true, None).lines,
            3
        );
        assert_eq!(
            presentation(&"x".repeat(217), false, false, true, None).lines,
            4
        );
        assert_eq!(
            presentation(&"x".repeat(72 * 12), false, false, true, None).lines,
            10
        );
    }

    #[test]
    fn empty_ask_disables_send_until_work_is_described() {
        let empty = presentation("  ", false, false, true, None);
        assert!(empty.send_disabled);
        assert_eq!(
            empty.send_accessibility_label,
            "Send work unavailable: Write a task to start"
        );

        let filled = presentation("Ship the feature", false, false, true, None);
        assert!(!filled.send_disabled);
        assert_eq!(filled.send_accessibility_label, "Send work");
    }

    #[test]
    fn seats_loading_disables_send_without_an_inline_warning() {
        let state = presentation(
            "Ship the feature",
            false,
            false,
            true,
            Some("Available seats are still loading."),
        );
        assert!(state.send_disabled);
        assert!(
            state
                .send_accessibility_label
                .contains("Available seats are still loading")
        );
    }

    #[test]
    fn sending_state_disables_send_and_announces_progress() {
        let state = presentation("Ship the feature", true, false, true, None);
        assert!(state.send_disabled);
        assert_eq!(state.send_accessibility_label, "Sending work");
    }

    #[test]
    fn missing_send_handler_disables_the_control() {
        let state = presentation("Ship the feature", false, false, false, None);
        assert!(state.send_disabled);
        assert_eq!(state.send_accessibility_label, "Send work unavailable");
    }
}
